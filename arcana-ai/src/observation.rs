// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Observation encoding (feature vectors for neural networks).
//!
//! Implements the E2 strategy from spec §14.2 — fixed-length
//! feature-based encoding, designed to generalize across the full
//! card pool without per-card embeddings or one-hots. Card-specific
//! features (per-name presence, per-set distribution, learned card
//! embeddings) are deliberately deferred until the registry has
//! stabilized; v0 reads only structural signals available on every
//! [`GameState`] today.
//!
//! # Trait shape — non-negotiable design points
//!
//! * **`encode_into(&mut [f32])` is the primary method.** The
//!   convenience [`Encoder::encode`] is a default impl that
//!   allocates a fresh `Vec`. Hot-loop callsites (MCTS rollouts,
//!   policy forward passes, replay-buffer fills) must not allocate
//!   per call — they hit `encode_into` against a pre-sized buffer
//!   (NumPy / `tch::Tensor` storage, etc.).
//! * **`perspective: Option<PlayerId>` is mandatory from day 1.**
//!   AlphaZero-style self-play encodes from the active player's
//!   perspective so a single network plays both sides; retrofitting
//!   this later means re-training every checkpoint. `None` is the
//!   canonical (perspective-agnostic) view, useful for symmetric
//!   value heads and for offline debugging.
//! * **Dimension is exposed as a `pub const`** (see
//!   [`BASIC_E2_DIM_TWO_PLAYERS`]). Downstream code (PyO3 wrapper,
//!   training scripts) sizes buffers off this constant; silent
//!   drift would invalidate loaded checkpoints catastrophically, so
//!   it lives behind an explicit-update test ([`tests::dim_is_stable`]).
//!
//! # v0 feature budget
//!
//! Per-player block (50 floats) + game-level block (20 floats) +
//! perspective indicators (3 floats) = **123 floats for 2 players**.
//! The per-player block now includes identity-free *card-aware*
//! aggregates: an 8-bucket CMC histogram of controlled permanents and
//! per-keyword presence on controlled creatures. Spec §14.2 budgets
//! 1500-2500 for the *finished* E2 — the remaining gap closes when
//! true card-identity features land (embeddings / per-name signals);
//! the scaffolding here is what those features hook into.
//!
//! # Normalization
//!
//! All scalars must come back in roughly `[-1, 1]` for stable
//! neural-net training. Extreme cases (40-mana ritual chains,
//! milled-deck library = 0) must not blow past that range or
//! produce NaN. The two helpers below codify the normalization
//! strategy:
//!
//! * [`sat_tanh`] — saturating, for fields with a typical range and
//!   an extreme tail (life, mana pool size, total power, turn
//!   number).
//! * [`log_size`] — log-scale clamped to `[0, 1]`, for zone sizes
//!   where small-value resolution matters and the tail compresses
//!   gracefully.

use std::collections::HashMap;

use arcana_core::effects::KeywordAbility;
use arcana_core::objects::GameObject;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, Color, CounterKind, PlayerId, PtValue, SmallString};
use arcana_core::zones::Zone;

// =============================================================================
// Trait
// =============================================================================

/// One-shot encoder: `(GameState, perspective) → Vec<f32>` of fixed
/// length [`Self::dim`]. See module docs for design rationale on the
/// `encode_into` signature and the `perspective` parameter.
pub trait Encoder {
    /// Length of the output vector. Must be deterministic over the
    /// lifetime of an [`Encoder`] instance — downstream consumers
    /// pre-size buffers off this value.
    fn dim(&self) -> usize;

    /// Encode `state` into `buf` from the perspective of
    /// `perspective`. `Some(p)` reorders per-player feature blocks
    /// so the perspective player is first; `None` writes blocks in
    /// canonical player-id order and zeros the perspective
    /// indicators.
    ///
    /// # Panics
    /// Panics if `buf.len() < self.dim()`. Implementations write
    /// exactly `self.dim()` floats and leave anything past that
    /// untouched.
    fn encode_into(
        &self,
        state: &GameState,
        perspective: Option<PlayerId>,
        buf: &mut [f32],
    );

    /// Allocating convenience wrapper. Tests, debug tooling, and
    /// one-off use only — hot paths use `encode_into`.
    fn encode(&self, state: &GameState, perspective: Option<PlayerId>) -> Vec<f32> {
        let mut buf = vec![0.0; self.dim()];
        self.encode_into(state, perspective, &mut buf);
        buf
    }
}

// =============================================================================
// BasicE2Encoder
// =============================================================================

/// Per-player feature count. Update [`BASIC_E2_DIM_TWO_PLAYERS`]
/// constant whenever this changes — `tests::dim_is_stable` enforces
/// the explicit-update discipline.
const PER_PLAYER_FEATURES: usize = 50;
/// Game-level feature count (turn, phase, step, combat, stack,
/// storm).
const GAME_LEVEL_FEATURES: usize = 20;
/// Perspective indicators (am-I-active-player, do-I-have-priority,
/// game-over). Zero when perspective is `None`.
const PERSPECTIVE_FEATURES: usize = 3;

/// Total vector length emitted by [`BasicE2Encoder`] for a 2-player
/// game. Exposed as `pub const` so downstream tooling (PyO3 wrapper,
/// rollout buffers) can size at compile time.
///
/// Update with deliberate intent — silent drift breaks loaded
/// checkpoints. The matching test [`tests::dim_is_stable`] is the
/// gate.
pub const BASIC_E2_DIM_TWO_PLAYERS: usize =
    2 * PER_PLAYER_FEATURES + GAME_LEVEL_FEATURES + PERSPECTIVE_FEATURES;

/// How [`BasicE2Encoder`] aggregates creature power and toughness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CreaturePtMode {
    /// Static printed base `o.characteristics.power` / `.toughness` (A2.3 baseline).
    Printed,
    /// Layer-computed `state.computed_power(o.id)` / `state.computed_toughness(o.id)`,
    /// clamped `>= 0` per creature (matching `MaterialValue`; includes `+1/+1`
    /// counters, lords, anthems, auras, equipment, and pump effects; A2.4).
    Computed,
}

impl CreaturePtMode {
    /// Short CLI/config tag (`"printed_pt"` or `"computed_pt"`).
    pub fn short_tag(self) -> &'static str {
        match self {
            CreaturePtMode::Printed => "printed_pt",
            CreaturePtMode::Computed => "computed_pt",
        }
    }

    /// Full provenance tag stored in `meta.json`.
    pub fn meta_tag(self) -> &'static str {
        match self {
            CreaturePtMode::Printed => "basic_e2_printed_pt",
            CreaturePtMode::Computed => "basic_e2_computed_pt",
        }
    }

    /// Parse `"printed_pt"` / `"basic_e2_printed_pt"` or `"computed_pt"` / `"basic_e2_computed_pt"`.
    pub fn from_tag(s: &str) -> Result<Self, String> {
        match s {
            "printed_pt" | "basic_e2_printed_pt" => Ok(CreaturePtMode::Printed),
            "computed_pt" | "basic_e2_computed_pt" => Ok(CreaturePtMode::Computed),
            other => Err(format!("unknown encoder tag {other:?} (expected printed_pt or computed_pt)")),
        }
    }
}

/// E2 (feature-based) encoder, v0. Identity-free — reads only
/// structural aggregates every [`GameState`] exposes (counts, an
/// 8-bucket CMC histogram, per-keyword presence), never a specific
/// card name. Future revisions add true card-identity features
/// (embeddings / per-name signals) once the registry stabilizes.
///
/// It reads whatever state it is given, hidden zones included: the
/// opponent's hand composition and the true card under a face-down
/// permanent are in a true state's encoding. For a value that sees only
/// what the perspective player sees, encode
/// [`crate::information_set::project`]'s state.
#[derive(Debug, Clone)]
pub struct BasicE2Encoder {
    num_players: u8,
    pt_mode: CreaturePtMode,
}

impl BasicE2Encoder {
    pub fn new(num_players: u8) -> Self {
        Self::with_pt_mode(num_players, CreaturePtMode::Printed)
    }

    pub fn with_pt_mode(num_players: u8, pt_mode: CreaturePtMode) -> Self {
        assert!(num_players >= 1, "at least one player required");
        Self { num_players, pt_mode }
    }

    /// Convenience for the default 2-player setup (printed P/T, A2.3 baseline).
    /// Dim equals [`BASIC_E2_DIM_TWO_PLAYERS`].
    pub fn for_two_players() -> Self {
        Self::new(2)
    }

    /// Convenience for the 2-player setup with layer-computed creature P/T (A2.4).
    /// Same 123-float layout (`BASIC_E2_DIM_TWO_PLAYERS`).
    pub fn for_two_players_computed_pt() -> Self {
        Self::with_pt_mode(2, CreaturePtMode::Computed)
    }

    pub fn pt_mode(&self) -> CreaturePtMode {
        self.pt_mode
    }
}

impl Default for BasicE2Encoder {
    fn default() -> Self {
        Self::for_two_players()
    }
}

impl Encoder for BasicE2Encoder {
    fn dim(&self) -> usize {
        PER_PLAYER_FEATURES * self.num_players as usize
            + GAME_LEVEL_FEATURES
            + PERSPECTIVE_FEATURES
    }

    fn encode_into(
        &self,
        state: &GameState,
        perspective: Option<PlayerId>,
        buf: &mut [f32],
    ) {
        let dim = self.dim();
        assert!(
            buf.len() >= dim,
            "buf too small: need {dim}, got {}",
            buf.len()
        );

        // Player ordering: perspective first, then remaining players
        // in canonical id order. None → canonical id order.
        let order = player_order(self.num_players, perspective);

        let mut cursor = 0;
        for &player_id in &order {
            encode_player_block(
                state,
                player_id,
                self.pt_mode,
                &mut buf[cursor..cursor + PER_PLAYER_FEATURES],
            );
            cursor += PER_PLAYER_FEATURES;
        }

        encode_game_level_block(state, &mut buf[cursor..cursor + GAME_LEVEL_FEATURES]);
        cursor += GAME_LEVEL_FEATURES;

        encode_perspective_block(
            state,
            perspective,
            &mut buf[cursor..cursor + PERSPECTIVE_FEATURES],
        );
        cursor += PERSPECTIVE_FEATURES;

        debug_assert_eq!(cursor, dim);
    }
}

// =============================================================================
// IdentityEncoder — card-identity features over a fixed vocabulary
// =============================================================================

/// Visible zones the identity block reads, from the perspective player's view.
/// Deliberately excludes opponent hand + all libraries (hidden information a
/// real player cannot see). Order is the per-vocab-card feature-block layout.
const ID_ZONES: usize = 5; // own hand, own bf, opp bf, own gy, opp gy

/// Public alias for the 5 perspective-relative visible zones used by sparse
/// card-identity representations (`0=own hand`, `1=own bf`, `2=opp bf`,
/// `3=own gy`, `4=opp gy`).
pub const VISIBLE_ID_ZONES: usize = ID_ZONES;

/// Collect sparse `(zone_slot * vocab_len + vocab_idx)` `u16` tokens for every
/// vocabulary card present in the 5 perspective-visible zones of `state`
/// (`0=own hand`, `1=own bf`, `2=opp bf`, `3=own gy`, `4=opp gy`).
///
/// Multiple copies of a card in the same zone emit multiple identical tokens so
/// `EmbeddingBag(mode="sum")` equals a linear projection of the count vector.
/// Tokens are appended to `out` and the appended slice is sorted, so the same
/// cards give the same tokens whatever order they came in.
///
/// Caller must pass a projected state (`information_set::project`) when
/// opponent face-down permanents may exist on the battlefield.
pub fn collect_visible_card_tokens(
    state: &GameState,
    perspective: Option<PlayerId>,
    index: &HashMap<SmallString, usize>,
    vocab_len: usize,
    out: &mut Vec<u16>,
) {
    if vocab_len == 0 {
        return;
    }
    assert!(
        vocab_len * VISIBLE_ID_ZONES <= u16::MAX as usize,
        "vocab_len ({vocab_len}) * VISIBLE_ID_ZONES exceeds u16::MAX"
    );
    let start = out.len();
    let me = perspective.unwrap_or(0);
    let opp = state.opponents_of(me).next();

    let push_zone = |zone: Zone, slot: usize, out: &mut Vec<u16>| {
        let base = slot * vocab_len;
        for o in state.objects.objects_in_zone(zone) {
            if let Some(&idx) = index.get(&o.characteristics.name) {
                out.push((base + idx) as u16);
            }
        }
    };

    // Slot 0: own hand (visible to perspective player).
    push_zone(Zone::Hand(me), 0, out);
    // Slots 1 & 2: own and opponent battlefields (public zones).
    for o in state.objects.objects_in_zone(Zone::Battlefield) {
        let slot = if o.controller == me {
            1
        } else if Some(o.controller) == opp {
            2
        } else {
            continue;
        };
        if let Some(&idx) = index.get(&o.characteristics.name) {
            out.push((slot * vocab_len + idx) as u16);
        }
    }
    // Slots 3 & 4: own and opponent graveyards (public zones).
    push_zone(Zone::Graveyard(me), 3, out);
    if let Some(opp) = opp {
        push_zone(Zone::Graveyard(opp), 4, out);
    }

    out[start..].sort_unstable();
}

// =============================================================================
// BasicE3 extra structural features (A2.5 Probe 2B)
// =============================================================================

/// Per-player structural extras appended to `BasicE2(computed_pt)` in `BasicE3`.
///
/// Layout per player (`22` floats, all in `[-1, 1]`, perspective-symmetric):
/// - Group A (`0..3`, computed counts & mana):
///   - `0`: `log_size(computed_creatures)` (includes animated lands/vehicles)
///   - `1`: `log_size(tapped_computed_creatures)`
///   - `2`: `log_size(untapped_lands)`
/// - Group B (`3..8`, loyalty, counters, emblems):
///   - `3`: `sat_tanh(total_planeswalker_loyalty, 10.0)`
///   - `4`: `sat_tanh(max_planeswalker_loyalty, 6.0)`
///   - `5`: `sat_tanh(total_plus_one_counters, 10.0)`
///   - `6`: `log_size(creatures_with_plus_one_counters)`
///   - `7`: `log_size(command_zone_emblems)`
/// - Group C (`8..15`, board geometry):
///   - `8`: `sat_tanh(untapped_creature_power, 10.0)`
///   - `9`: `sat_tanh(untapped_creature_toughness, 10.0)`
///   - `10`: `sat_tanh(ready_attack_power, 10.0)` (untapped & (!summoning_sick || Haste))
///   - `11`: `sat_tanh(flying_power, 10.0)`
///   - `12`: `sat_tanh(trample_power, 10.0)`
///   - `13`: `sat_tanh(max_creature_power, 6.0)`
///   - `14`: `sat_tanh(max_creature_toughness, 6.0)`
/// - Group D (`15..18`, multi-scale):
///   - `15`: `log_size(computed_total_power)`
///   - `16`: `log_size(computed_total_toughness)`
///   - `17`: `sat_tanh(life, 5.0)`
/// - Group E (`18..22`, active combat & stack):
///   - `18`: `sat_tanh(attacking_power, 10.0)`
///   - `19`: `sat_tanh(unblocked_attacking_power, 10.0)`
///   - `20`: `sat_tanh(blocking_power, 10.0)`
///   - `21`: `log_size(stack_entries_controlled)`
pub const BASIC_E3_EXTRA_PER_PLAYER: usize = 22;

/// Total extra structural floats for a 2-player game (`2 * 22 = 44`), ordered
/// `[perspective_player (22) | opponent (22)]` (canonical `[0, 1]` when `None`).
pub const BASIC_E3_EXTRA_DIM_TWO_PLAYERS: usize = 2 * BASIC_E3_EXTRA_PER_PLAYER;

/// Total vector length emitted by [`BasicE3Encoder`] for a 2-player game:
/// `BasicE2(computed_pt)` (123) + `BasicE3` extras (44) = **167 floats**.
pub const BASIC_E3_DIM_TWO_PLAYERS: usize =
    BASIC_E2_DIM_TWO_PLAYERS + BASIC_E3_EXTRA_DIM_TWO_PLAYERS;

/// E3 (identity-free structural) encoder for 2-player games (A2.5):
/// concatenates [`BasicE2Encoder::for_two_players_computed_pt`] (`0..123`) and
/// [`encode_e3_extras_into`] (`123..167`). Caller must pass a projected state
/// (`information_set::project`) to enforce hidden-information honesty.
#[derive(Debug, Clone, Copy, Default)]
pub struct BasicE3Encoder;

impl BasicE3Encoder {
    pub fn for_two_players() -> Self {
        Self
    }
}

impl Encoder for BasicE3Encoder {
    fn dim(&self) -> usize {
        BASIC_E3_DIM_TWO_PLAYERS
    }

    fn encode_into(&self, state: &GameState, perspective: Option<PlayerId>, buf: &mut [f32]) {
        assert!(
            buf.len() >= BASIC_E3_DIM_TWO_PLAYERS,
            "buf too small: need {}, got {}",
            BASIC_E3_DIM_TWO_PLAYERS,
            buf.len()
        );
        BasicE2Encoder::for_two_players_computed_pt().encode_into(
            state,
            perspective,
            &mut buf[..BASIC_E2_DIM_TWO_PLAYERS],
        );
        let extra: &mut [f32; BASIC_E3_EXTRA_DIM_TWO_PLAYERS] = (&mut buf
            [BASIC_E2_DIM_TWO_PLAYERS..BASIC_E3_DIM_TWO_PLAYERS])
            .try_into()
            .expect("exact BasicE3 extra slice");
        encode_e3_extras_into(state, perspective, extra);
    }
}

/// Which 2-player leaf encoder an `AWGT` checkpoint or corpus export uses.
///
/// Embedded as `encoder_code` in `AWGT` v2 headers (`1`, `2`, `3`) and checked
/// strictly against feature dimension `d` at load time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LeafEncoderKind {
    /// `BasicE2Encoder` with static printed P/T (`123` floats, AWGT v1/v2 code `1`).
    BasicE2Printed,
    /// `BasicE2Encoder` with layer-computed P/T (`123` floats, AWGT v2 code `2`).
    BasicE2Computed,
    /// `BasicE3Encoder` (`BasicE2(computed_pt)` + 44 structural extras, `167` floats, AWGT v2 code `3`).
    BasicE3,
}

impl From<CreaturePtMode> for LeafEncoderKind {
    fn from(mode: CreaturePtMode) -> Self {
        match mode {
            CreaturePtMode::Printed => LeafEncoderKind::BasicE2Printed,
            CreaturePtMode::Computed => LeafEncoderKind::BasicE2Computed,
        }
    }
}

impl LeafEncoderKind {
    /// Input feature dimension for a 2-player game.
    pub const fn dim(self) -> usize {
        match self {
            LeafEncoderKind::BasicE2Printed | LeafEncoderKind::BasicE2Computed => {
                BASIC_E2_DIM_TWO_PLAYERS
            }
            LeafEncoderKind::BasicE3 => BASIC_E3_DIM_TWO_PLAYERS,
        }
    }

    /// `AWGT` v2 `encoder_code` integer.
    pub const fn to_code(self) -> u32 {
        match self {
            LeafEncoderKind::BasicE2Printed => 1,
            LeafEncoderKind::BasicE2Computed => 2,
            LeafEncoderKind::BasicE3 => 3,
        }
    }

    pub fn from_code(code: u32) -> Result<Self, String> {
        match code {
            1 => Ok(LeafEncoderKind::BasicE2Printed),
            2 => Ok(LeafEncoderKind::BasicE2Computed),
            3 => Ok(LeafEncoderKind::BasicE3),
            other => Err(format!("unknown AWGT encoder code {other}")),
        }
    }

    /// Short CLI/config tag (`"printed_pt"`, `"computed_pt"`, `"basic_e3"`).
    pub const fn short_tag(self) -> &'static str {
        match self {
            LeafEncoderKind::BasicE2Printed => "printed_pt",
            LeafEncoderKind::BasicE2Computed => "computed_pt",
            LeafEncoderKind::BasicE3 => "basic_e3",
        }
    }

    /// Provenance tag stored in `meta.json`.
    pub const fn meta_tag(self) -> &'static str {
        match self {
            LeafEncoderKind::BasicE2Printed => "basic_e2_printed_pt",
            LeafEncoderKind::BasicE2Computed => "basic_e2_computed_pt",
            LeafEncoderKind::BasicE3 => "basic_e3",
        }
    }

    pub fn from_tag(s: &str) -> Result<Self, String> {
        match s {
            "printed_pt" | "basic_e2_printed_pt" => Ok(LeafEncoderKind::BasicE2Printed),
            "computed_pt" | "basic_e2_computed_pt" => Ok(LeafEncoderKind::BasicE2Computed),
            "basic_e3" => Ok(LeafEncoderKind::BasicE3),
            other => Err(format!(
                "unknown encoder tag {other:?} (expected printed_pt, computed_pt, or basic_e3)"
            )),
        }
    }

    /// Underlying creature P/T mode (`Printed` for `BasicE2Printed`, `Computed`
    /// for `BasicE2Computed` and `BasicE3`).
    pub const fn pt_mode(self) -> CreaturePtMode {
        match self {
            LeafEncoderKind::BasicE2Printed => CreaturePtMode::Printed,
            LeafEncoderKind::BasicE2Computed | LeafEncoderKind::BasicE3 => CreaturePtMode::Computed,
        }
    }

    /// Encode a 2-player state into `buf[..self.dim()]` without heap allocation.
    pub fn encode_two_players_into(
        self,
        state: &GameState,
        perspective: Option<PlayerId>,
        buf: &mut [f32],
    ) {
        match self {
            LeafEncoderKind::BasicE2Printed => {
                BasicE2Encoder::for_two_players().encode_into(state, perspective, buf);
            }
            LeafEncoderKind::BasicE2Computed => {
                BasicE2Encoder::for_two_players_computed_pt().encode_into(state, perspective, buf);
            }
            LeafEncoderKind::BasicE3 => {
                BasicE3Encoder::for_two_players().encode_into(state, perspective, buf);
            }
        }
    }
}

/// Encode the 44 perspective-symmetric `BasicE3` extra structural features for
/// a 2-player game into `buf`.
///
/// Like [`BasicE2Encoder::encode_into`], caller must pass a projected state
/// (`information_set::project`) to enforce hidden-information honesty.
pub fn encode_e3_extras_into(
    state: &GameState,
    perspective: Option<PlayerId>,
    buf: &mut [f32; BASIC_E3_EXTRA_DIM_TWO_PLAYERS],
) {
    let order = player_order(2, perspective);
    for (slot, &player_id) in order.iter().enumerate() {
        let start = slot * BASIC_E3_EXTRA_PER_PLAYER;
        encode_e3_player_extras(
            state,
            player_id,
            &mut buf[start..start + BASIC_E3_EXTRA_PER_PLAYER],
        );
    }
}

fn encode_e3_player_extras(state: &GameState, player: PlayerId, buf: &mut [f32]) {
    debug_assert_eq!(buf.len(), BASIC_E3_EXTRA_PER_PLAYER);

    let mut computed_creatures: usize = 0;
    let mut tapped_computed_creatures: usize = 0;
    let mut untapped_lands: usize = 0;

    let mut total_loyalty: u32 = 0;
    let mut max_loyalty: u32 = 0;
    let mut total_p1p1: u32 = 0;
    let mut creatures_with_p1p1: usize = 0;

    let mut computed_total_power: i32 = 0;
    let mut computed_total_toughness: i32 = 0;
    let mut untapped_power: i32 = 0;
    let mut untapped_toughness: i32 = 0;
    let mut ready_attack_power: i32 = 0;
    let mut flying_power: i32 = 0;
    let mut trample_power: i32 = 0;
    let mut max_power: i32 = 0;
    let mut max_toughness: i32 = 0;

    for o in state.objects.objects_in_zone(Zone::Battlefield) {
        if o.controller != player {
            continue;
        }
        let Some(chars) = state.characteristics_view(o.id) else {
            continue;
        };
        let tapped = o.is_tapped();

        if chars.is_land() && !tapped {
            untapped_lands += 1;
        }
        if chars.types.is_planeswalker() {
            let loy = o.count_counters(CounterKind::Loyalty);
            total_loyalty = total_loyalty.saturating_add(loy);
            if loy > max_loyalty {
                max_loyalty = loy;
            }
        }
        let p1p1 = o.count_counters(CounterKind::PlusOnePlusOne);
        total_p1p1 = total_p1p1.saturating_add(p1p1);

        if chars.is_creature() {
            computed_creatures += 1;
            if tapped {
                tapped_computed_creatures += 1;
            }
            if p1p1 > 0 {
                creatures_with_p1p1 += 1;
            }
            let p = match chars.power {
                Some(PtValue::Fixed(v)) => v.max(0),
                _ => 0,
            };
            let t = match chars.toughness {
                Some(PtValue::Fixed(v)) => v.max(0),
                _ => 0,
            };
            computed_total_power = computed_total_power.saturating_add(p);
            computed_total_toughness = computed_total_toughness.saturating_add(t);
            if p > max_power {
                max_power = p;
            }
            if t > max_toughness {
                max_toughness = t;
            }
            if !tapped {
                untapped_power = untapped_power.saturating_add(p);
                untapped_toughness = untapped_toughness.saturating_add(t);
                if !o.status.summoning_sick || chars.keywords.contains(&KeywordAbility::Haste) {
                    ready_attack_power = ready_attack_power.saturating_add(p);
                }
            }
            if chars.keywords.contains(&KeywordAbility::Flying) {
                flying_power = flying_power.saturating_add(p);
            }
            if chars.keywords.contains(&KeywordAbility::Trample) {
                trample_power = trample_power.saturating_add(p);
            }
        }
    }

    let emblems = state
        .objects
        .objects_in_zone(Zone::Command)
        .filter(|o| o.controller == player)
        .count();

    let mut attacking_power: i32 = 0;
    let mut unblocked_attacking_power: i32 = 0;
    let mut blocking_power: i32 = 0;
    if let Some(ref combat) = state.combat {
        for a in &combat.attackers {
            if state
                .objects
                .get(a.object_id)
                .is_some_and(|o| o.controller == player)
            {
                let p = state.computed_power(a.object_id).unwrap_or(0).max(0);
                attacking_power = attacking_power.saturating_add(p);
                if !a.is_blocked {
                    unblocked_attacking_power = unblocked_attacking_power.saturating_add(p);
                }
            }
        }
        for b in &combat.blockers {
            if state
                .objects
                .get(b.object_id)
                .is_some_and(|o| o.controller == player)
            {
                let p = state.computed_power(b.object_id).unwrap_or(0).max(0);
                blocking_power = blocking_power.saturating_add(p);
            }
        }
    }

    let stack_ctrl = state
        .stack
        .iter()
        .filter(|e| e.controller == player)
        .count();

    let mut i = 0;
    // Group A (0..3): computed counts & untapped mana.
    buf[i] = log_size(computed_creatures); i += 1;
    buf[i] = log_size(tapped_computed_creatures); i += 1;
    buf[i] = log_size(untapped_lands); i += 1;

    // Group B (3..8): loyalty, +1/+1 counters, emblems.
    buf[i] = sat_tanh(total_loyalty as f32, 10.0); i += 1;
    buf[i] = sat_tanh(max_loyalty as f32, 6.0); i += 1;
    buf[i] = sat_tanh(total_p1p1 as f32, 10.0); i += 1;
    buf[i] = log_size(creatures_with_p1p1); i += 1;
    buf[i] = log_size(emblems); i += 1;

    // Group C (8..15): board geometry (untapped, attack-ready, evasive, max P/T).
    buf[i] = sat_tanh(untapped_power as f32, 10.0); i += 1;
    buf[i] = sat_tanh(untapped_toughness as f32, 10.0); i += 1;
    buf[i] = sat_tanh(ready_attack_power as f32, 10.0); i += 1;
    buf[i] = sat_tanh(flying_power as f32, 10.0); i += 1;
    buf[i] = sat_tanh(trample_power as f32, 10.0); i += 1;
    buf[i] = sat_tanh(max_power as f32, 6.0); i += 1;
    buf[i] = sat_tanh(max_toughness as f32, 6.0); i += 1;

    // Group D (15..18): multi-scale P/T and sharp low-life resolution.
    buf[i] = log_size(computed_total_power.max(0) as usize); i += 1;
    buf[i] = log_size(computed_total_toughness.max(0) as usize); i += 1;
    buf[i] = sat_tanh(state.player(player).life as f32, 5.0); i += 1;

    // Group E (18..22): active combat & stack ownership.
    buf[i] = sat_tanh(attacking_power as f32, 10.0); i += 1;
    buf[i] = sat_tanh(unblocked_attacking_power as f32, 10.0); i += 1;
    buf[i] = sat_tanh(blocking_power as f32, 10.0); i += 1;
    buf[i] = log_size(stack_ctrl); i += 1;

    debug_assert_eq!(i, BASIC_E3_EXTRA_PER_PLAYER);
}

/// [`BasicE2Encoder`] plus **card-identity** features over a fixed vocabulary
/// (e.g. a capsule's card pool). It APPENDS, per vocabulary card, a count in
/// each of [`ID_ZONES`] visible zones (own hand, own battlefield, opponent
/// battlefield, own graveyard, opponent graveyard) — never opponent hand or any
/// library. This is the identity-vs-identity-free ablation lever: the base 123
/// features are board-shape aggregates that cannot see *which* cards are in play,
/// so a learned value over base-only cannot represent synergy; the appended
/// counts let it.
///
/// Layout: `[ base (base.dim()) | id (vocab_len * ID_ZONES) ]`, id indexed
/// `zone_slot * vocab_len + vocab_index`. Perspective-relative (own/opp resolved
/// from `perspective`, defaulting to player 0 when `None`).
#[derive(Debug, Clone)]
pub struct IdentityEncoder {
    base: BasicE2Encoder,
    /// Card-name (interned [`SmallString`]) → dense vocabulary index.
    index: HashMap<SmallString, usize>,
    vocab_len: usize,
}

impl IdentityEncoder {
    /// Build the vocabulary from a set of card ids (their definition names) —
    /// the capsule's legal pool. Duplicate ids collapse; unknown ids are skipped.
    pub fn from_card_ids(num_players: u8, ids: &[CardId], reg: &CardRegistry) -> Self {
        let mut index: HashMap<SmallString, usize> = HashMap::new();
        let mut vocab_len = 0;
        for &cid in ids {
            if let Some(def) = reg.get(cid) {
                if !index.contains_key(&def.name) {
                    index.insert(def.name, vocab_len);
                    vocab_len += 1;
                }
            }
        }
        Self { base: BasicE2Encoder::new(num_players), index, vocab_len }
    }

    /// Number of distinct cards in the identity vocabulary.
    pub fn vocab_len(&self) -> usize {
        self.vocab_len
    }

    /// Increment the count of every vocabulary card among `objects` at `slot`.
    fn tally<'a>(
        &self,
        objects: impl Iterator<Item = &'a GameObject>,
        slot: usize,
        id: &mut [f32],
    ) {
        for o in objects {
            if let Some(&idx) = self.index.get(&o.characteristics.name) {
                id[slot * self.vocab_len + idx] += 1.0;
            }
        }
    }
}

impl Encoder for IdentityEncoder {
    fn dim(&self) -> usize {
        self.base.dim() + self.vocab_len * ID_ZONES
    }

    fn encode_into(&self, state: &GameState, perspective: Option<PlayerId>, buf: &mut [f32]) {
        let dim = self.dim();
        assert!(buf.len() >= dim, "buf too small: need {dim}, got {}", buf.len());

        let base_dim = self.base.dim();
        self.base.encode_into(state, perspective, &mut buf[..base_dim]);

        let id = &mut buf[base_dim..dim];
        for x in id.iter_mut() {
            *x = 0.0;
        }
        if self.vocab_len == 0 {
            return;
        }

        let me = perspective.unwrap_or(0);
        let opp = state.opponents_of(me).next();

        // own hand (slot 0) — visible to the perspective player.
        self.tally(state.objects.objects_in_zone(Zone::Hand(me)), 0, id);
        // battlefields (slots 1 own / 2 opp) — public zone, controller-split.
        for o in state.objects.objects_in_zone(Zone::Battlefield) {
            let slot = if o.controller == me {
                1
            } else if Some(o.controller) == opp {
                2
            } else {
                continue;
            };
            if let Some(&idx) = self.index.get(&o.characteristics.name) {
                id[slot * self.vocab_len + idx] += 1.0;
            }
        }
        // graveyards (slots 3 own / 4 opp) — public zones.
        self.tally(state.objects.objects_in_zone(Zone::Graveyard(me)), 3, id);
        if let Some(opp) = opp {
            self.tally(state.objects.objects_in_zone(Zone::Graveyard(opp)), 4, id);
        }
    }
}

// =============================================================================
// Player block (PER_PLAYER_FEATURES floats)
// =============================================================================

fn encode_player_block(
    state: &GameState,
    player: PlayerId,
    pt_mode: CreaturePtMode,
    buf: &mut [f32],
) {
    debug_assert_eq!(buf.len(), PER_PLAYER_FEATURES);
    let p = state.player(player);
    let mut i = 0;

    // Scalars (7).
    buf[i] = sat_tanh(p.life as f32, 20.0);
    i += 1;
    buf[i] = sat_tanh(p.poison_counters as f32, 5.0);
    i += 1;
    buf[i] = sat_tanh(p.energy as f32, 5.0);
    i += 1;
    buf[i] = sat_tanh(p.experience as f32, 5.0);
    i += 1;
    buf[i] = sat_tanh(p.land_plays_remaining as f32, 2.0);
    i += 1;
    buf[i] = if p.has_lost { 1.0 } else { 0.0 };
    i += 1;
    buf[i] = if p.has_conceded { 1.0 } else { 0.0 };
    i += 1;

    // Mana pool total (1).
    buf[i] = sat_tanh(p.mana_pool.total() as f32, 5.0);
    i += 1;

    // Zone sizes (4): library, hand, graveyard, exile-owned.
    buf[i] = log_size(state.zone_count(Zone::Library(player)));
    i += 1;
    buf[i] = log_size(state.zone_count(Zone::Hand(player)));
    i += 1;
    buf[i] = log_size(state.zone_count(Zone::Graveyard(player)));
    i += 1;
    let exile_owned = state
        .objects
        .objects_in_zone(Zone::Exile)
        .filter(|o| o.owner == player)
        .count();
    buf[i] = log_size(exile_owned);
    i += 1;

    // Battlefield aggregates — controller-filtered. Materialize once
    // since we walk the same set six times. Cheap for v0; the
    // per-zone index in arcana-core (deferred follow-up #254) makes
    // this proportional to controller's permanent count when it
    // lands.
    let bf: Vec<&GameObject> = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == player)
        .collect();

    // By type (5).
    buf[i] = log_size(bf.iter().filter(|o| o.is_creature()).count());
    i += 1;
    buf[i] = log_size(bf.iter().filter(|o| o.is_land()).count());
    i += 1;
    buf[i] = log_size(bf.iter().filter(|o| o.is_artifact()).count());
    i += 1;
    buf[i] = log_size(bf.iter().filter(|o| o.is_enchantment()).count());
    i += 1;
    buf[i] = log_size(bf.iter().filter(|o| o.is_planeswalker()).count());
    i += 1;

    // Tapped by type (5).
    buf[i] = log_size(bf.iter().filter(|o| o.is_creature() && o.is_tapped()).count());
    i += 1;
    buf[i] = log_size(bf.iter().filter(|o| o.is_land() && o.is_tapped()).count());
    i += 1;
    buf[i] = log_size(bf.iter().filter(|o| o.is_artifact() && o.is_tapped()).count());
    i += 1;
    buf[i] = log_size(
        bf.iter()
            .filter(|o| o.is_enchantment() && o.is_tapped())
            .count(),
    );
    i += 1;
    buf[i] = log_size(
        bf.iter()
            .filter(|o| o.is_planeswalker() && o.is_tapped())
            .count(),
    );
    i += 1;

    // By color (5) — counts permanents containing each WUBRG color.
    // A multicolor card contributes to multiple bins. Colorless
    // permanents don't appear in any of these bins (intentional —
    // their absence is itself a signal).
    for color in Color::all() {
        let count = bf
            .iter()
            .filter(|o| o.characteristics.colors.contains(color))
            .count();
        buf[i] = log_size(count);
        i += 1;
    }

    // Creature aggregates (3): total power, total toughness, total
    // damage. PtValue::Fixed contributions only — variable values
    // (`*`, `1+*`, …) drop out for v0 since their interpretation
    // depends on context not yet plumbed into observation. Acceptable
    // imprecision; revisit when those cards reach the pool.
    let mut total_power: i32 = 0;
    let mut total_toughness: i32 = 0;
    let mut total_damage: u32 = 0;
    for o in bf.iter().filter(|o| o.is_creature()) {
        match pt_mode {
            CreaturePtMode::Printed => {
                if let Some(PtValue::Fixed(v)) = o.characteristics.power {
                    total_power += v;
                }
                if let Some(PtValue::Fixed(v)) = o.characteristics.toughness {
                    total_toughness += v;
                }
            }
            CreaturePtMode::Computed => {
                if let Some(v) = state.computed_power(o.id) {
                    total_power += v.max(0);
                }
                if let Some(v) = state.computed_toughness(o.id) {
                    total_toughness += v.max(0);
                }
            }
        }
        total_damage += o.damage_marked;
    }
    buf[i] = sat_tanh(total_power as f32, 10.0);
    i += 1;
    buf[i] = sat_tanh(total_toughness as f32, 10.0);
    i += 1;
    buf[i] = sat_tanh(total_damage as f32, 10.0);
    i += 1;

    // Mana-value distribution (8): bins 0,1,2,3,4,5,6,7+.
    for cmc in 0u32..7 {
        let count = bf
            .iter()
            .filter(|o| o.characteristics.mana_value() == cmc)
            .count();
        buf[i] = log_size(count);
        i += 1;
    }
    let cmc_seven_plus = bf
        .iter()
        .filter(|o| o.characteristics.mana_value() >= 7)
        .count();
    buf[i] = log_size(cmc_seven_plus);
    i += 1;

    // Card-aware: keyword presence on controlled creatures (8). The aggregate
    // blocks above are board-shape only (type/color/CMC/P-T); these capture what
    // the creatures DO — evasion, combat tricks, resilience — which materially
    // changes a position's value. Layer-aware (counts granted keywords).
    for kw in [
        KeywordAbility::Flying, KeywordAbility::Trample, KeywordAbility::Deathtouch,
        KeywordAbility::Lifelink, KeywordAbility::FirstStrike, KeywordAbility::Vigilance,
        KeywordAbility::Menace, KeywordAbility::Indestructible,
    ] {
        let count = bf.iter()
            .filter(|o| o.is_creature() && state.has_keyword(o.id, &kw))
            .count();
        buf[i] = log_size(count);
        i += 1;
    }

    // Card-aware: hand composition (4). The plain hand-size count above can't
    // tell 7 lands from 7 spells; lands / creatures / other-spells / total mana
    // value capture mana-screw-vs-flood, gas, and curve. These read the hand
    // in the state given: on a true state, the opponent's real hand. In the
    // perspective player's projection (`information_set::project`) a hidden
    // card is blank, counted as an "other spell" of mana value 0, so the
    // hidden hand shows only its size, which is public.
    let hand: Vec<&GameObject> = state.objects.objects_in_zone(Zone::Hand(player)).collect();
    buf[i] = log_size(hand.iter().filter(|o| o.is_land()).count());
    i += 1;
    buf[i] = log_size(hand.iter().filter(|o| o.is_creature()).count());
    i += 1;
    buf[i] = log_size(hand.iter().filter(|o| !o.is_land() && !o.is_creature()).count());
    i += 1;
    let hand_mv: u32 = hand.iter().map(|o| o.characteristics.mana_value()).sum();
    buf[i] = sat_tanh(hand_mv as f32, 10.0);
    i += 1;

    debug_assert_eq!(i, PER_PLAYER_FEATURES);
}

// =============================================================================
// Game-level block (GAME_LEVEL_FEATURES floats)
// =============================================================================

fn encode_game_level_block(state: &GameState, buf: &mut [f32]) {
    debug_assert_eq!(buf.len(), GAME_LEVEL_FEATURES);
    let mut i = 0;

    // Turn number — saturating because turn 1 vs 5 is meaningful but
    // turn 15 vs 16 is not.
    buf[i] = sat_tanh(state.turn.turn_number as f32, 10.0);
    i += 1;

    // Phase one-hot (5).
    let phases = [
        Phase::Beginning,
        Phase::PreCombatMain,
        Phase::Combat,
        Phase::PostCombatMain,
        Phase::Ending,
    ];
    for ph in phases {
        buf[i] = if state.turn.phase == ph { 1.0 } else { 0.0 };
        i += 1;
    }

    // Step one-hot (11).
    let steps = [
        Step::Untap,
        Step::Upkeep,
        Step::Draw,
        Step::Main,
        Step::BeginCombat,
        Step::DeclareAttackers,
        Step::DeclareBlockers,
        Step::CombatDamage,
        Step::CombatDamageRegular,
        Step::EndCombat,
        Step::End,
    ];
    for st in steps {
        buf[i] = if state.turn.step == st { 1.0 } else { 0.0 };
        i += 1;
    }
    // Cleanup is omitted from the one-hot intentionally: it's
    // engine-internal; agents never have priority during cleanup
    // unless an ability triggered, in which case the engine routes
    // back through the phase/step machinery. Encoding it would just
    // waste a dim.

    // Combat present (1).
    buf[i] = if state.combat.is_some() { 1.0 } else { 0.0 };
    i += 1;

    // Stack depth (1) — log so deep stacks don't dominate.
    buf[i] = log_size(state.stack.len());
    i += 1;

    // Storm count (1).
    buf[i] = sat_tanh(state.storm_count as f32, 5.0);
    i += 1;

    debug_assert_eq!(i, GAME_LEVEL_FEATURES);
}

// =============================================================================
// Perspective block (PERSPECTIVE_FEATURES floats)
// =============================================================================

fn encode_perspective_block(
    state: &GameState,
    perspective: Option<PlayerId>,
    buf: &mut [f32],
) {
    debug_assert_eq!(buf.len(), PERSPECTIVE_FEATURES);
    match perspective {
        None => {
            // Canonical (perspective-agnostic) view: all-zero so
            // value networks consuming this can stay symmetric.
            for x in buf.iter_mut() {
                *x = 0.0;
            }
        }
        Some(p) => {
            buf[0] = if state.active_player() == p { 1.0 } else { 0.0 };
            buf[1] = if state.priority_player() == p { 1.0 } else { 0.0 };
            buf[2] = if state.is_game_over() { 1.0 } else { 0.0 };
        }
    }
}

// =============================================================================
// Helpers
// =============================================================================

/// Player ordering for the per-player blocks: perspective first
/// (when supplied), then remaining players in canonical id order.
fn player_order(num_players: u8, perspective: Option<PlayerId>) -> Vec<PlayerId> {
    let mut out: Vec<PlayerId> = Vec::with_capacity(num_players as usize);
    if let Some(p) = perspective {
        if p < num_players {
            out.push(p);
        }
    }
    for id in 0..num_players {
        if Some(id) != perspective {
            out.push(id);
        }
    }
    debug_assert_eq!(out.len(), num_players as usize);
    out
}

/// Saturating tanh-style normalization: `value / scale → tanh`. Maps
/// any real input into `(-1, 1)`. Scale picks where the curve "bends"
/// — e.g. `sat_tanh(life, 20)` gives ~0.76 at 20 life, ~0.96 at 40,
/// and saturates beyond.
#[inline]
fn sat_tanh(value: f32, scale: f32) -> f32 {
    crate::portable::tanh(value / scale)
}

/// Log-scale size normalization: `log(size + 1) / log(MAX + 1)`,
/// clamped to `[0, 1]`. Preserves resolution at small zone sizes
/// (where strategy distinctions live), compresses the tail.
/// `MAX = 60` chosen so a maximally-sized library still maps inside
/// the unit interval.
#[inline]
fn log_size(size: usize) -> f32 {
    const MAX_LOG: f32 = 4.110874; // ln(60 + 1)
    let v = crate::portable::ln((size as f32) + 1.0) / MAX_LOG;
    v.clamp(0.0, 1.0)
}

// =============================================================================
// tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn enc() -> BasicE2Encoder {
        BasicE2Encoder::for_two_players()
    }

    // -- dim ------------------------------------------------------------

    #[test]
    fn dim_is_stable() {
        // Constant + Encoder::dim() must agree. Update both
        // deliberately when feature counts change; silent drift
        // would invalidate any loaded checkpoint sized off the
        // public constant.
        assert_eq!(enc().dim(), BASIC_E2_DIM_TWO_PLAYERS);
        assert_eq!(BASIC_E2_DIM_TWO_PLAYERS, 123);
    }

    #[test]
    fn dim_scales_with_player_count() {
        let three = BasicE2Encoder::new(3);
        assert_eq!(
            three.dim(),
            3 * PER_PLAYER_FEATURES + GAME_LEVEL_FEATURES + PERSPECTIVE_FEATURES
        );
    }

    /// IdentityEncoder: dim = base + vocab*ID_ZONES; its first `base` features
    /// exactly equal BasicE2Encoder's output (append-only); the identity block is
    /// all-zero on a fresh game (nothing yet in any tracked zone); and encoding
    /// never panics for either perspective.
    #[test]
    fn identity_encoder_appends_and_matches_base() {
        use arcana_core::engine::new_game;
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        // Vocabulary = the deck's cards.
        let id = IdentityEncoder::from_card_ids(2, &deck, &reg);
        let base = BasicE2Encoder::for_two_players();

        assert!(id.vocab_len() > 0, "vocab should be non-empty");
        assert_eq!(id.dim(), base.dim() + id.vocab_len() * ID_ZONES);

        let (state, _y) = new_game(vec![deck.clone(), deck.clone()], &reg, 5);
        let fb = base.encode(&state, Some(0));
        let fi = id.encode(&state, Some(0));
        assert_eq!(fi.len(), id.dim());
        // Append-only: the base prefix is byte-identical.
        assert_eq!(&fi[..base.dim()], &fb[..], "identity block must not disturb base features");
        // Both perspectives encode without panic + right length.
        assert_eq!(id.encode(&state, Some(1)).len(), id.dim());
        assert_eq!(id.encode(&state, None).len(), id.dim());
    }

    // -- output shape ---------------------------------------------------

    #[test]
    fn encode_returns_dim_floats() {
        let state = GameState::new(2, 0);
        let v = enc().encode(&state, Some(0));
        assert_eq!(v.len(), BASIC_E2_DIM_TWO_PLAYERS);
    }

    #[test]
    fn encode_into_panics_on_undersized_buf() {
        let state = GameState::new(2, 0);
        let mut buf = vec![0.0f32; BASIC_E2_DIM_TWO_PLAYERS - 1];
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            enc().encode_into(&state, Some(0), &mut buf);
        }));
        assert!(result.is_err());
    }

    // -- determinism ----------------------------------------------------

    #[test]
    fn encoding_is_deterministic() {
        let state = GameState::new(2, 42);
        let a = enc().encode(&state, Some(0));
        let b = enc().encode(&state, Some(0));
        assert_eq!(a, b);
    }

    // -- finiteness -----------------------------------------------------

    #[test]
    fn all_outputs_are_finite() {
        // Encode a handful of representative states (initial + with
        // result variants set). A richer "1000 random reachable
        // states" test belongs in arcana-cli's replay tooling once
        // it can drive games — for v0 this catches the obvious
        // NaN-inducing field regressions (life going negative,
        // poison spiking, etc.).
        use arcana_core::state::GameResult;
        let mut states = vec![GameState::new(2, 0)];

        let mut s = GameState::new(2, 0);
        s.player_mut(0).life = -100;
        s.player_mut(1).life = 1_000_000;
        states.push(s);

        let mut s = GameState::new(2, 0);
        s.player_mut(0).poison_counters = 50;
        s.player_mut(0).energy = 10_000;
        states.push(s);

        let mut s = GameState::new(2, 0);
        s.result = Some(GameResult::Win(0));
        states.push(s);

        let perspectives: [Option<PlayerId>; 3] = [None, Some(0), Some(1)];
        for state in &states {
            for &perspective in &perspectives {
                let v = enc().encode(state, perspective);
                for (i, &x) in v.iter().enumerate() {
                    assert!(
                        x.is_finite(),
                        "non-finite output at index {i}: {x} (perspective={perspective:?})"
                    );
                }
            }
        }
    }

    // -- perspective-flip symmetry --------------------------------------

    #[test]
    fn perspective_flip_swaps_per_player_blocks() {
        // Different life totals so the two player blocks are
        // distinguishable.
        let mut state = GameState::new(2, 0);
        state.player_mut(0).life = 17;
        state.player_mut(1).life = 13;

        let from_p0 = enc().encode(&state, Some(0));
        let from_p1 = enc().encode(&state, Some(1));

        // Per-player blocks should be SWAPPED:
        //   from_p0[block_0] == from_p1[block_1]
        //   from_p0[block_1] == from_p1[block_0]
        let block_0 = 0..PER_PLAYER_FEATURES;
        let block_1 = PER_PLAYER_FEATURES..(2 * PER_PLAYER_FEATURES);
        assert_eq!(from_p0[block_0.clone()], from_p1[block_1.clone()]);
        assert_eq!(from_p0[block_1.clone()], from_p1[block_0.clone()]);

        // Game-level block must be identical (perspective-invariant).
        let game = (2 * PER_PLAYER_FEATURES)..(2 * PER_PLAYER_FEATURES + GAME_LEVEL_FEATURES);
        assert_eq!(from_p0[game.clone()], from_p1[game]);
    }

    // -- canonical (None) view ------------------------------------------

    #[test]
    fn perspective_none_zeros_indicators() {
        let state = GameState::new(2, 0);
        let v = enc().encode(&state, None);
        let start = 2 * PER_PLAYER_FEATURES + GAME_LEVEL_FEATURES;
        for i in 0..PERSPECTIVE_FEATURES {
            assert_eq!(
                v[start + i],
                0.0,
                "perspective indicator {i} should be 0 when perspective=None"
            );
        }
    }

    #[test]
    fn perspective_none_uses_canonical_player_order() {
        let mut state = GameState::new(2, 0);
        state.player_mut(0).life = 17;
        state.player_mut(1).life = 13;

        let from_none = enc().encode(&state, None);
        let from_p0 = enc().encode(&state, Some(0));

        // None should match Some(0) in per-player ordering since
        // canonical id order starts with 0 anyway.
        let blocks = 0..(2 * PER_PLAYER_FEATURES);
        assert_eq!(from_none[blocks.clone()], from_p0[blocks]);
    }

    // -- initial-state sanity ------------------------------------------

    #[test]
    fn initial_state_life_normalizes_to_expected_value() {
        let state = GameState::new(2, 0);
        let v = enc().encode(&state, Some(0));
        // life=20 → tanh(20/20) = tanh(1) ≈ 0.7616
        let expected = (1.0f32).tanh();
        assert!(
            (v[0] - expected).abs() < 1e-5,
            "expected ~{expected}, got {}",
            v[0]
        );
    }

    // -- helpers --------------------------------------------------------

    #[test]
    fn sat_tanh_saturates_in_extremes() {
        assert!(sat_tanh(0.0, 5.0).abs() < 1e-6);
        assert!(sat_tanh(1e9, 5.0) > 0.999);
        assert!(sat_tanh(-1e9, 5.0) < -0.999);
    }

    #[test]
    fn log_size_is_zero_at_zero_and_clamps_at_max() {
        assert_eq!(log_size(0), 0.0);
        let big = log_size(1_000_000);
        assert!(big <= 1.0);
        assert!(big > 0.5);
    }

    #[test]
    fn player_order_perspective_first() {
        assert_eq!(player_order(2, Some(0)), vec![0, 1]);
        assert_eq!(player_order(2, Some(1)), vec![1, 0]);
        assert_eq!(player_order(2, None), vec![0, 1]);
        assert_eq!(player_order(3, Some(2)), vec![2, 0, 1]);
    }

    // -- object safety --------------------------------------------------

    #[test]
    fn encoder_trait_is_object_safe() {
        let _: Box<dyn Encoder> = Box::new(BasicE2Encoder::for_two_players());
    }

    // -- hidden information (A2.3's precondition) ---------------------

    use arcana_core::objects::ObjectId;
    use crate::information_set::project;

    /// A game after the opening draw, both seats on `sample_deck(7)`.
    fn opening() -> (GameState, CardRegistry, Vec<CardId>) {
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let (state, _y) = arcana_core::engine::new_game(vec![deck.clone(), deck.clone()], &reg, 5);
        (state, reg, deck)
    }

    /// Exchange two objects' card identities (card, characteristics,
    /// abilities), leaving ids, owners, zones and every public count alone.
    fn swap_identity(s: &mut GameState, a: ObjectId, b: ObjectId) {
        let take = |s: &GameState, id: ObjectId| {
            let o = s.objects.get(id).unwrap();
            (o.card_id, o.characteristics.clone(), o.abilities.clone())
        };
        let (ia, ib) = (take(s, a), take(s, b));
        for (id, (card, chars, abilities)) in [(a, ib), (b, ia)] {
            let o = s.objects.get_mut(id).unwrap();
            o.card_id = card;
            o.characteristics = chars;
            o.abilities = abilities;
        }
    }

    /// A land in `from` and a nonland in `to`, both owned by `p`.
    fn land_and_spell(s: &GameState, p: PlayerId, from: Zone, to: Zone) -> (ObjectId, ObjectId) {
        let land = s.objects.ids_in_zone_sorted(from).into_iter()
            .find(|&id| s.objects.get(id).unwrap().is_land()).expect("a land");
        let spell = s.objects.ids_in_zone_sorted(to).into_iter()
            .find(|&id| !s.objects.get(id).unwrap().is_land()).expect("a nonland");
        assert_eq!(s.objects.get(land).unwrap().owner, p);
        (land, spell)
    }

    fn encoders(deck: &[CardId], reg: &CardRegistry) -> Vec<Box<dyn Encoder>> {
        vec![Box::new(BasicE2Encoder::for_two_players()),
             Box::new(BasicE2Encoder::for_two_players_computed_pt()),
             Box::new(BasicE3Encoder::for_two_players()),
             Box::new(IdentityEncoder::from_card_ids(2, deck, reg))]
    }

    /// The encoders read the opponent's hand composition from the state they
    /// are given: on a true state that is hidden information. A learner that
    /// must not see hidden cards has to encode the mover's projection.
    #[test]
    fn raw_encoding_reads_the_opponents_hand() {
        let (s, _reg, _deck) = opening();
        let mut t = s.clone();
        let (land, spell) = land_and_spell(&s, 1, Zone::Hand(1), Zone::Library(1));
        swap_identity(&mut t, land, spell);
        assert_ne!(enc().encode(&s, Some(0)), enc().encode(&t, Some(0)),
            "the raw encoding no longer sees the opponent's hand; update the A2.3 registration's note");
    }

    /// Encoded from the mover's projection, two states that differ only in
    /// which of the opponent's cards are in hand and which in library, in
    /// either library's order, or in the card under an opponent's face-down
    /// permanent encode identically. (The split between hand and library is
    /// what the opponent's hidden zones hide; the decklist is public.)
    #[test]
    fn projected_encoding_is_blind_to_hidden_cards() {
        let (s, reg, deck) = opening();
        let me = 0;
        let view = |st: &GameState| project(st, me).state;
        let mut variants: Vec<(&str, GameState)> = Vec::new();

        // The opponent's hand against their library.
        let mut t = s.clone();
        let (land, spell) = land_and_spell(&s, 1, Zone::Hand(1), Zone::Library(1));
        swap_identity(&mut t, land, spell);
        variants.push(("opponent hand", t));

        // Each library's order: its top card against a card of the other
        // kind (land or not) further down.
        for p in [0, 1] {
            let mut t = s.clone();
            let lib = &s.player(p).library_top_to_bottom;
            let top = lib[0];
            let top_is_land = s.objects.get(top).unwrap().is_land();
            let other = *lib.iter().find(|&&id| s.objects.get(id).unwrap().is_land() != top_is_land)
                .expect("a card of the other kind in the library");
            swap_identity(&mut t, top, other);
            variants.push((if p == 0 { "own library order" } else { "opponent library order" }, t));
        }

        // A face-down opponent permanent, really a land against really a spell.
        let (land, spell) = land_and_spell(&s, 1, Zone::Library(1), Zone::Library(1));
        let mut a = s.clone();
        a.objects.set_zone(land, Zone::Battlefield);
        a.objects.get_mut(land).unwrap().status.face_down = true;
        let mut b = a.clone();
        swap_identity(&mut b, land, spell);
        for e in encoders(&deck, &reg) {
            assert_ne!(e.encode(&a, Some(me)), e.encode(&b, Some(me)),
                "raw: the face-down permanent's true card shows");
            assert_eq!(e.encode(&view(&a), Some(me)), e.encode(&view(&b), Some(me)),
                "projected: the face-down permanent's true card shows");
        }

        for e in encoders(&deck, &reg) {
            let base = e.encode(&view(&s), Some(me));
            for (what, t) in &variants {
                assert_eq!(base, e.encode(&view(t), Some(me)), "projected encoding sees the {what}");
            }
            // The encoders read a library's size, never its cards, so the
            // raw encoding is blind to library order too: these cases guard
            // the encoders against a feature that reads the top card.
            let raw = e.encode(&s, Some(me));
            for (what, t) in variants.iter().filter(|(w, _)| w.ends_with("order")) {
                assert_eq!(raw, e.encode(t, Some(me)), "raw encoding sees the {what}");
            }
        }
    }

    /// The same swap in the mover's own hand does change the projected
    /// encoding: the test above is not blind by construction.
    #[test]
    fn projected_encoding_sees_the_movers_own_hand() {
        let (s, reg, deck) = opening();
        let mut t = s.clone();
        let (land, spell) = land_and_spell(&s, 0, Zone::Hand(0), Zone::Library(0));
        swap_identity(&mut t, land, spell);
        for e in encoders(&deck, &reg) {
            assert_ne!(e.encode(&project(&s, 0).state, Some(0)), e.encode(&project(&t, 0).state, Some(0)));
        }
    }

    /// A2.4 regression: `CreaturePtMode::Computed` reads layer-computed power
    /// and toughness (including `+1/+1` counters and continuous pumps), leaves
    /// all other 121 features bit-identical to `Printed`, and matches `Printed`
    /// identically on an unmodified board.
    #[test]
    fn computed_pt_sees_plus_one_counters_and_continuous_pumps() {
        use arcana_core::layers::{ContinuousEffect, Duration};
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::types::{CounterKind, TypeLine};

        let printed = BasicE2Encoder::for_two_players();
        let computed = BasicE2Encoder::for_two_players_computed_pt();
        assert_eq!(printed.dim(), computed.dim());

        // Plain board: a 2/3 creature with no counters or continuous effects.
        let mut state = GameState::new(2, 1);
        let mut bear_ch = Characteristics::default();
        bear_ch.types = TypeLine(TypeLine::CREATURE);
        bear_ch.power = Some(PtValue::Fixed(2));
        bear_ch.toughness = Some(PtValue::Fixed(3));
        let bear = GameObject::new(1, 0, Zone::Battlefield, 0, bear_ch);
        state.objects.insert(bear);

        assert_eq!(
            printed.encode(&state, Some(0)),
            computed.encode(&state, Some(0)),
            "unmodified board must encode identically in Printed and Computed modes"
        );

        // Add a 0/0 Scales-style creature with four +1/+1 counters (like Walking Ballista)
        // plus a +2/+1 continuous anthem on controlled creatures.
        let mut ballista_ch = Characteristics::default();
        ballista_ch.types = TypeLine(TypeLine::CREATURE);
        ballista_ch.power = Some(PtValue::Fixed(0));
        ballista_ch.toughness = Some(PtValue::Fixed(0));
        let mut ballista = GameObject::new(2, 0, Zone::Battlefield, 0, ballista_ch);
        ballista.add_counters(CounterKind::PlusOnePlusOne, 4);
        state.objects.insert(ballista);

        state.add_continuous_effect(ContinuousEffect::anthem(1, 0, 2, 1, Duration::EndOfTurn));

        let fp = printed.encode(&state, Some(0));
        let fc = computed.encode(&state, Some(0));

        // Player 0 creature total_power is at index 27, total_toughness at 28
        // (7 scalars + 1 mana + 4 zones + 5 types + 5 tapped + 5 colors = 27).
        assert_eq!(fp[27], sat_tanh(2.0, 10.0), "Printed sees only base 2 power");
        assert_eq!(fp[28], sat_tanh(3.0, 10.0), "Printed sees only base 3 toughness");
        // Computed: Bear (2+2)/(3+1) = 4/4 + Ballista (0+4+2)/(0+4+1) = 6/5 -> total 10/9.
        assert_eq!(fc[27], sat_tanh(10.0, 10.0), "Computed must include +1/+1 counters and pump power");
        assert_eq!(fc[28], sat_tanh(9.0, 10.0), "Computed must include +1/+1 counters and pump toughness");

        // Every other feature in the 123-float vector must be bit-identical.
        for idx in 0..BASIC_E2_DIM_TWO_PLAYERS {
            if idx == 27 || idx == 28 {
                continue;
            }
            assert_eq!(fp[idx], fc[idx], "unexpected difference at feature index {idx}");
        }
    }

    #[test]
    fn e3_extras_perspective_symmetry_and_hidden_info_honesty() {
        let (s, reg, deck) = opening();
        let me = 0;
        let view = |st: &GameState| project(st, me).state;

        // Build deterministic sorted card vocabulary from `deck`.
        let mut names: Vec<SmallString> = Vec::new();
        for &cid in &deck {
            if let Some(def) = reg.get(cid) {
                if !names.contains(&def.name) {
                    names.push(def.name);
                }
            }
        }
        let vocab_index: HashMap<SmallString, usize> =
            names.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        let vlen = names.len();

        let e3 = |st: &GameState, p: Option<PlayerId>| {
            let mut buf = [0.0f32; BASIC_E3_EXTRA_DIM_TWO_PLAYERS];
            encode_e3_extras_into(st, p, &mut buf);
            buf
        };
        let toks = |st: &GameState, p: Option<PlayerId>| {
            let mut out = Vec::new();
            collect_visible_card_tokens(st, p, &vocab_index, vlen, &mut out);
            out
        };

        // Perspective flip swaps [0..22] and [22..44].
        let mut diff_life = s.clone();
        diff_life.player_mut(0).life = 17;
        diff_life.player_mut(1).life = 4;
        let p0 = e3(&diff_life, Some(0));
        let p1 = e3(&diff_life, Some(1));
        assert_eq!(p0[..BASIC_E3_EXTRA_PER_PLAYER], p1[BASIC_E3_EXTRA_PER_PLAYER..]);
        assert_eq!(p0[BASIC_E3_EXTRA_PER_PLAYER..], p1[..BASIC_E3_EXTRA_PER_PLAYER]);
        assert_eq!(e3(&diff_life, None), p0);

        // Hidden-info variants: opp hand/lib swap, own lib order, opp lib order, opp face-down.
        let mut variants: Vec<(&str, GameState)> = Vec::new();
        let mut t = s.clone();
        let (land, spell) = land_and_spell(&s, 1, Zone::Hand(1), Zone::Library(1));
        swap_identity(&mut t, land, spell);
        variants.push(("opponent hand", t));

        for p in [0, 1] {
            let mut t = s.clone();
            let lib = &s.player(p).library_top_to_bottom;
            let top = lib[0];
            let top_is_land = s.objects.get(top).unwrap().is_land();
            let other = *lib.iter().find(|&&id| s.objects.get(id).unwrap().is_land() != top_is_land)
                .expect("a card of the other kind in the library");
            swap_identity(&mut t, top, other);
            variants.push((if p == 0 { "own library order" } else { "opponent library order" }, t));
        }

        let base_e3 = e3(&view(&s), Some(me));
        let base_toks = toks(&view(&s), Some(me));
        for (what, v) in &variants {
            assert_eq!(base_e3, e3(&view(v), Some(me)), "E3 extras leaked {what}");
            assert_eq!(base_toks, toks(&view(v), Some(me)), "sparse card tokens leaked {what}");
        }

        // Face-down opponent permanent (land vs spell): projected E3 & tokens must match.
        let (land, spell) = land_and_spell(&s, 1, Zone::Library(1), Zone::Library(1));
        let mut a = s.clone();
        a.objects.set_zone(land, Zone::Battlefield);
        a.objects.get_mut(land).unwrap().status.face_down = true;
        let mut b = a.clone();
        swap_identity(&mut b, land, spell);
        assert_eq!(e3(&view(&a), Some(me)), e3(&view(&b), Some(me)), "E3 extras leaked face-down card");
        assert_eq!(toks(&view(&a), Some(me)), toks(&view(&b), Some(me)), "sparse tokens leaked face-down card");

        // Own hand swap MUST change sparse tokens (proving the test is not vacuously blind).
        let mut own_swap = s.clone();
        let (own_land, own_spell) = land_and_spell(&s, 0, Zone::Hand(0), Zone::Library(0));
        swap_identity(&mut own_swap, own_land, own_spell);
        assert_ne!(toks(&view(&s), Some(me)), toks(&view(&own_swap), Some(me)));
    }

    #[test]
    fn e3_extras_captures_rules_combat_counters_loyalty_and_emblems() {
        use arcana_core::combat::{AttackerInfo, BlockerInfo, CombatState};
        use arcana_core::layers::{ContinuousEffect, ContinuousEffectKind, Duration, Layer};
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::stack::StackEntry;
        use arcana_core::targets::TargetSelection;
        use arcana_core::types::TypeLine;

        let mut state = GameState::new(2, 1);
        state.player_mut(0).life = 6;
        state.player_mut(1).life = 20;

        // 1. Untapped land animated into a 3/3 creature via Layer 4 + Layer 7b effects
        //    (tests computed_creatures & untapped_lands & ready_attack_power).
        let mut land_ch = Characteristics::default();
        land_ch.types = TypeLine(TypeLine::LAND);
        let mut land = GameObject::new(1, 0, Zone::Battlefield, 0, land_ch);
        land.status.summoning_sick = false;
        state.objects.insert(land);
        state.add_continuous_effect(ContinuousEffect {
            source: 1,
            layer: Layer::L4Type,
            timestamp: 0,
            duration: Duration::EndOfTurn,
            dependency: None,
            printed: None,
            kind: ContinuousEffectKind::AddType {
                target: 1,
                types: TypeLine(TypeLine::CREATURE),
            },
        });
        state.add_continuous_effect(ContinuousEffect::set_pt(
            1,
            1,
            3,
            3,
            Duration::EndOfTurn,
        ));

        // 2. Tapped 2/2 flying creature with 2 +1/+1 counters -> computed 4/4 flying, tapped.
        let mut flyer_ch = Characteristics::default();
        flyer_ch.types = TypeLine(TypeLine::CREATURE);
        flyer_ch.power = Some(PtValue::Fixed(2));
        flyer_ch.toughness = Some(PtValue::Fixed(2));
        flyer_ch.keywords.push(KeywordAbility::Flying);
        let mut flyer = GameObject::new(2, 0, Zone::Battlefield, 0, flyer_ch);
        flyer.status.tapped = true;
        flyer.add_counters(CounterKind::PlusOnePlusOne, 2);
        state.objects.insert(flyer);

        // 3. Untapped summoning-sick 5/4 trample creature (cannot attack yet, counts for untapped & trample & max P/T).
        let mut tramp_ch = Characteristics::default();
        tramp_ch.types = TypeLine(TypeLine::CREATURE);
        tramp_ch.power = Some(PtValue::Fixed(5));
        tramp_ch.toughness = Some(PtValue::Fixed(4));
        tramp_ch.keywords.push(KeywordAbility::Trample);
        let mut tramp = GameObject::new(3, 0, Zone::Battlefield, 0, tramp_ch);
        tramp.status.summoning_sick = true;
        state.objects.insert(tramp);

        // 4. Planeswalker with 5 loyalty counters + a Command-zone emblem.
        let mut pw_ch = Characteristics::default();
        pw_ch.types = TypeLine(TypeLine::PLANESWALKER);
        let mut pw = GameObject::new(4, 0, Zone::Battlefield, 0, pw_ch);
        pw.add_counters(CounterKind::Loyalty, 5);
        state.objects.insert(pw);

        let emblem = GameObject::new(5, 0, Zone::Command, 0, Characteristics::default());
        state.objects.insert(emblem);

        // 5. Opponent 2/3 blocker creature.
        let mut opp_ch = Characteristics::default();
        opp_ch.types = TypeLine(TypeLine::CREATURE);
        opp_ch.power = Some(PtValue::Fixed(2));
        opp_ch.toughness = Some(PtValue::Fixed(3));
        let opp_cr = GameObject::new(6, 1, Zone::Battlefield, 0, opp_ch);
        state.objects.insert(opp_cr);

        // 6. Active combat: p0's animated 3/3 attacks (unblocked) and 4/4 flyer attacks (blocked by p1's 2/3).
        let mut combat = CombatState::new();
        combat.attackers.push(AttackerInfo {
            object_id: 1,
            defending_player: 1,
            defending_planeswalker: None,
            blocked_by: vec![],
            is_blocked: false,
        });
        combat.attackers.push(AttackerInfo {
            object_id: 2,
            defending_player: 1,
            defending_planeswalker: None,
            blocked_by: vec![6],
            is_blocked: true,
        });
        combat.blockers.push(BlockerInfo { object_id: 6, blocking: 2 });
        state.combat = Some(combat);

        // 7. One stack entry controlled by p0.
        state.stack.push(StackEntry::new_spell(
            7,
            0,
            0,
            Characteristics::default(),
            TargetSelection::default(),
            vec![],
            None,
        ));

        let mut buf = [0.0f32; BASIC_E3_EXTRA_DIM_TWO_PLAYERS];
        encode_e3_extras_into(&state, Some(0), &mut buf);

        // Player 0 (indices 0..22):
        assert_eq!(buf[0], log_size(3), "computed_creatures = animated land + flyer + trampler");
        assert_eq!(buf[1], log_size(1), "tapped_computed_creatures = flyer");
        assert_eq!(buf[2], log_size(1), "untapped_lands = animated land");
        assert_eq!(buf[3], sat_tanh(5.0, 10.0), "total_loyalty = 5");
        assert_eq!(buf[4], sat_tanh(5.0, 6.0), "max_loyalty = 5");
        assert_eq!(buf[5], sat_tanh(2.0, 10.0), "total_p1p1 = 2");
        assert_eq!(buf[6], log_size(1), "creatures_with_p1p1 = 1");
        assert_eq!(buf[7], log_size(1), "emblems = 1");
        assert_eq!(buf[8], sat_tanh(8.0, 10.0), "untapped_power = 3 + 5");
        assert_eq!(buf[9], sat_tanh(7.0, 10.0), "untapped_toughness = 3 + 4");
        assert_eq!(buf[10], sat_tanh(3.0, 10.0), "ready_attack_power = 3 (trampler is sick)");
        assert_eq!(buf[11], sat_tanh(4.0, 10.0), "flying_power = 4");
        assert_eq!(buf[12], sat_tanh(5.0, 10.0), "trample_power = 5");
        assert_eq!(buf[13], sat_tanh(5.0, 6.0), "max_power = 5");
        assert_eq!(buf[14], sat_tanh(4.0, 6.0), "max_toughness = 4");
        assert_eq!(buf[15], log_size(12), "computed_total_power = 3 + 4 + 5");
        assert_eq!(buf[16], log_size(11), "computed_total_toughness = 3 + 4 + 4");
        assert_eq!(buf[17], sat_tanh(6.0, 5.0), "sharp life scale");
        assert_eq!(buf[18], sat_tanh(7.0, 10.0), "attacking_power = 3 + 4");
        assert_eq!(buf[19], sat_tanh(3.0, 10.0), "unblocked_attacking_power = 3");
        assert_eq!(buf[20], sat_tanh(0.0, 10.0), "p0 blocking_power = 0");
        assert_eq!(buf[21], log_size(1), "p0 stack entries = 1");

        // Player 1 (indices 22..44): check blocking power = 2 and stack = 0.
        assert_eq!(buf[22 + 20], sat_tanh(2.0, 10.0), "p1 blocking_power = 2");
        assert_eq!(buf[22 + 21], log_size(0), "p1 stack entries = 0");

        // BasicE3Encoder must equal BasicE2(computed_pt) ++ encode_e3_extras_into bit-for-bit.
        let full = BasicE3Encoder::for_two_players().encode(&state, Some(0));
        assert_eq!(full.len(), BASIC_E3_DIM_TWO_PLAYERS);
        assert_eq!(BASIC_E3_DIM_TWO_PLAYERS, 167);
        let base = BasicE2Encoder::for_two_players_computed_pt().encode(&state, Some(0));
        assert_eq!(&full[..BASIC_E2_DIM_TWO_PLAYERS], &base[..]);
        assert_eq!(&full[BASIC_E2_DIM_TWO_PLAYERS..], &buf[..]);
    }
}
