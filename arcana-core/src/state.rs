// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Top-level game state and player state.
//!
//! Addendum Section 4.1 / Listing 1, Phase 1 Task #6. Depends on tasks 1–5.
//!
//! `GameState` is the root of every game. It contains all player state, all
//! in-game objects, the stack, turn/priority machinery, and the event log.
//! The spec's first design principle is "state is a value": every field must
//! be `Clone`-friendly so tree search can fork state cheaply.
//!
//! **TODO(serialize)**: `GameState` can't derive `Serialize`/`Deserialize`
//! yet. The blockers are `ContinuousEffect` (layers.rs) and
//! `ReplacementEffect` (replacement.rs) which carry bare `fn` pointers —
//! serde has no way to round-trip those. The fix is the `ConditionFnId`
//! registry pattern from addendum Section 12: replace `fn` fields with
//! `u32` IDs into a `CardRegistry` function table. Planned for Phase 3,
//! before Python bindings land.

use serde::{Serialize, Deserialize};
use std::collections::BTreeMap;

use crate::collections::{HashMap, HashSet};

use crate::combat::CombatState;
use crate::events::GameEvent;
use crate::format::FormatConfig;
use crate::mana::ManaPool;
use crate::objects::{ObjectArena, ObjectId, GameObject};
use crate::priority::PriorityState;
use crate::stack::StackEntry;
use crate::triggers::{DelayedTrigger, DoneLedger, TriggerLedger};
use crate::turn::TurnState;
use crate::types::PlayerId;
use crate::zones::{Zone, ZoneKind};

/// Default starting life for constructed formats (CR 103.4).
pub const DEFAULT_STARTING_LIFE: i32 = 20;

/// `next_object_id` starts at 1 so 0 can serve as [`NULL_OBJECT_ID`].
///
/// [`NULL_OBJECT_ID`]: crate::objects::NULL_OBJECT_ID
pub const FIRST_OBJECT_ID: ObjectId = 1;

// =============================================================================
// GameState
// =============================================================================

/// What this turn's events were about, for the `script::*_this_turn` helpers.
/// The event log gives only ids, and the last-known snapshots behind them go
/// at [`GameState::release_held_lki`], so each object is kept here until the
/// next turn begins. Every map is keyed by the id the event carries. An object
/// is as it was at the event, with its computed characteristics, and shared,
/// so cloning a state does not copy it.
#[derive(Clone, Debug, Default)]
pub(crate) struct TurnHistory {
    /// Spells, by the id each had on the stack, under their casters' control
    /// (A1.5dx).
    pub(crate) casts: HashMap<ObjectId, CastSpell>,
    /// Creatures declared as attackers, and who attacked with each (A1.5ee).
    pub(crate) attackers: HashMap<ObjectId, PlayerId>,
    /// Permanents as they entered the battlefield (A1.5ee).
    pub(crate) entries: HashMap<ObjectId, std::sync::Arc<GameObject>>,
    /// Permanents as they last existed on the battlefield, those that died
    /// among them (A1.5cn, A1.5ee).
    pub(crate) departures: HashMap<ObjectId, std::sync::Arc<GameObject>>,
    /// Those of them that left while attacking or blocking. Combat itself
    /// forgets a creature that has gone (CR 506.4).
    pub(crate) left_combat: HashMap<ObjectId, LeftCombat>,
}

/// What a creature was doing in combat as it left the battlefield
/// ([`TurnHistory::left_combat`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct LeftCombat {
    pub(crate) blocking: bool,
    /// No other creature was doing the same (CR 506.5). One that left in the
    /// same event was still there with it.
    pub(crate) alone: bool,
}

/// A spell as it was cast ([`TurnHistory::casts`]).
#[derive(Clone, Debug)]
pub(crate) struct CastSpell {
    pub(crate) spell: std::sync::Arc<GameObject>,
    /// The value chosen for `{X}`, which the object does not carry.
    pub(crate) x_value: Option<u32>,
}

/// One of several permanents that leave the battlefield together, as it was
/// before the first of them moved.
#[derive(Clone, Debug)]
pub(crate) struct StagedDeparture {
    pub(crate) characteristics: crate::objects::Characteristics,
    pub(crate) attachments: Vec<ObjectId>,
    /// What would replace its death, by effect id, in the order asked.
    pub(crate) death_replacements: Vec<(u64, crate::replacement::ReplacementKind)>,
}

// TODO(serialize): `GameState` transitively contains `ContinuousEffect`
// (layers.rs) and `ReplacementEffect` (replacement.rs) which carry bare
// `fn` pointers. Cannot derive Serialize/Deserialize until those migrate
// to `ConditionFnId` (addendum Section 12) in Phase 3. PlayerState,
// ObjectArena, and the event log *do* serialize individually.
#[derive(Clone, Debug)]
pub struct GameState {
    /// Per-player state (typically 2; extensible to multiplayer).
    pub players: Vec<PlayerState>,
    /// The stack (LIFO of spells and abilities).
    pub stack: Vec<StackEntry>,
    /// Every game object keyed by [`ObjectId`].
    pub objects: ObjectArena,
    /// Turn structure.
    pub turn: TurnState,
    /// Priority state.
    pub priority: PriorityState,
    /// Combat state — `Some` during combat phases.
    pub combat: Option<CombatState>,
    /// Continuous effects currently active (CR 613).
    pub continuous_effects: crate::layers::EffectList,
    /// Computed characteristics kept between queries while nothing they
    /// read has changed ([`crate::char_cache`]); empty in a clone.
    pub(crate) char_cache: crate::char_cache::StateCache,
    /// Replacement effects waiting to intercept would-be events (CR 614).
    pub replacement_effects: Vec<crate::replacement::ReplacementEffect>,
    /// The player who installed each replacement effect, keyed by the
    /// effect's id: its source's controller when
    /// [`Self::add_replacement_effect`] ran. "You" in a replacement's
    /// filters is the source's current controller while the source is
    /// in the arena, and this player once it has gone, so an effect a
    /// resolved spell installed never falls back to player 0 (A1.5ab).
    pub replacement_controllers: HashMap<u64, PlayerId>,
    /// Bookkeeping for printed static replacement effects installed by
    /// [`Self::install_printed_replacements`] (A1.5ec): maps the live
    /// replacement's `id` to
    /// `(source_id, installed_visible_face, static_def_index, replacement_index)`
    /// for idempotent installation, face gating on transform, and ability-loss
    /// suppression (CR 613.6).
    pub(crate) printed_replacement_tags: HashMap<u64, (ObjectId, u8, u16, u16)>,
    /// Delayed triggers waiting to fire.
    pub delayed_triggers: Vec<DelayedTrigger>,
    /// Fires-per-turn ledger for `TriggerFrequency::OncePerTurn`
    /// triggers (and the tally side of `OncePerGame`). Keyed by the
    /// `(source_id, trigger_id)` pair.
    pub triggers_fired_this_turn: TriggerLedger,
    /// Fires-per-game ledger for `TriggerFrequency::OncePerGame`.
    /// Cumulative across turns.
    pub triggers_fired_this_game: TriggerLedger,
    /// What was done this turn by abilities that say "Do this only once
    /// each turn" (`TriggerFrequency::DoOncePerTurn`).
    pub done_this_turn: DoneLedger,
    /// Monotonic counter for continuous-effect timestamps (CR 613.7).
    pub timestamp_counter: u64,
    /// Index into [`event_log`] marking how far the engine's
    /// triggered-ability scanner has processed. Events before this
    /// cursor have already been considered for trigger firing;
    /// events at or after it are pending. Advanced by
    /// [`crate::engine::step`]'s settle loop (Gap #2).
    ///
    /// [`event_log`]: Self::event_log
    pub trigger_event_cursor: usize,
    /// Attachment-granted abilities whose event predicates matched when
    /// emitted. Collected after SBAs alongside the other pending triggers;
    /// a host/Aura leaving or a later grant/loss cannot rewrite that event.
    pub(crate) captured_attachment_triggers: Vec<crate::triggers::CapturedAttachmentTrigger>,
    /// Format configuration — starting life, hand sizes, mulligan
    /// rule, deck constraints. Defaults to
    /// [`FormatConfig::standard_2026`]; override via
    /// [`crate::engine::new_game_with_format`].
    pub format: FormatConfig,
    /// Seed for the deterministic RNG. Task #20 will replace this with a
    /// full `ChaCha8Rng` once we need to draw / shuffle.
    pub rng_seed: u64,
    /// Number of spells cast this turn. Incremented in
    /// [`Self::announce_spell_on_stack`] (cast path); copies do NOT
    /// increment per CR 707.10. Reset to 0 in
    /// [`crate::turn::TurnState::start_next_turn`]. Storm reads the
    /// snapshot taken on the cast spell's
    /// [`crate::stack::StackEntry::storm_count_at_cast`] — the value
    /// AT cast time (not at resolution).
    pub storm_count: u32,
    /// Monotonic counter for unique object ids. Use
    /// [`allocate_object_id`](Self::allocate_object_id) to draw.
    pub next_object_id: ObjectId,
    /// Game result — `None` while in progress.
    pub result: Option<GameResult>,
    /// Event log for trigger matching and replay.
    pub event_log: Vec<GameEvent>,
    /// A mid-resolution choice waiting for the agent's response. When
    /// `Some`, the engine yields
    /// [`crate::engine::EngineYield::PendingDecision`] with
    /// [`crate::actions::DecisionContext::ResolutionChoice`] and no
    /// other actions are legal except
    /// [`crate::actions::Action::SubmitResolutionChoice`] (and
    /// [`crate::actions::Action::Concede`]). See the
    /// [resolution-choice framework][arch] design for semantics.
    ///
    /// Single-slot (Phase 2-A): effects that need multiple choices
    /// decompose into sequential single-choice submissions.
    ///
    /// [arch]: crate::actions::PendingChoice
    pub pending_choice: Option<crate::actions::PendingChoice>,
    /// Monotonic id allocator for [`Self::pending_choice`]. Each new
    /// choice gets a fresh id; submitting a response with a stale id
    /// is a hard error.
    pub next_choice_id: u64,
    /// A spell/ability resolution that parked itself mid-way when one
    /// of its effects pushed a [`Self::pending_choice`]. Resumed by the
    /// engine once the choice is answered.
    pub pending_resolution: Option<crate::actions::PendingResolution>,
    /// Card-declared entry clauses needed by the synchronous zone mover.
    /// Populated from the registry at the engine boundary (A1.5bj).
    pub(crate) entry_specs: HashMap<crate::types::CardId, Vec<crate::registry::EntersWithSpec>>,
    pub(crate) pending_entry: Option<crate::entry::PendingEntry>,
    pub(crate) entry_continuations: std::collections::VecDeque<crate::entry::EntryContinuation>,
    /// Scratch slot set by the engine around effect execution so
    /// stack-resolution effects (Scry, Surveil, Tutor, Ward, …) can
    /// reach the resolving stack entry's id for [`crate::actions::ChoiceContext::ResolvingStack`].
    /// Only non-`None` while inside an effect call dispatched from
    /// [`crate::engine::resolve_top_of_stack`] (or its resumption).
    pub currently_resolving: Option<ObjectId>,
    /// Controller of the currently resolving stack entry (spell, activated
    /// ability, or triggered ability). Set and cleared alongside
    /// [`Self::currently_resolving`] so effects such as [`crate::effects::Effect::CopySpell`]
    /// assign ownership/control of copies to the resolving player per CR 707.10
    /// even when the resolving entry is an ability with no arena object.
    pub currently_resolving_controller: Option<PlayerId>,
    /// Source of the currently resolving stack entry: the spell itself, or
    /// the object whose ability it is. Set and cleared alongside
    /// [`Self::currently_resolving`]. A delayed triggered ability made
    /// while it resolves has this source (CR 603.7d, 603.7e).
    pub currently_resolving_source: Option<ObjectId>,
    /// How long [`Self::event_log`] was when the resolving stack entry
    /// began to resolve: what it has moved since is read from there
    /// ([`Self::moved_in_this_resolution`]). Kept while the resolution is
    /// parked on a choice, cleared when its last effect is done.
    pub(crate) resolution_began_at: Option<usize>,
    /// Follow-up semantics for the current [`Self::pending_choice`]
    /// when it's a [`crate::actions::ChoiceKind::PickCards`]. The
    /// effect that pushed the choice fills this slot; the dispatcher
    /// takes and applies it to the answered ids. `None` is valid when
    /// the PickCards handler is hardcoded (e.g. Legend-rule SBA).
    pub pending_choice_follow_up: Option<crate::actions::ChoiceFollowUp>,
    /// Companion slot to a pending
    /// [`crate::actions::ChoiceKind::ChooseTargets`]: the actual
    /// requirements the agent's submitted [`crate::targets::TargetSelection`]
    /// must satisfy. Lives outside `ChoiceKind` because
    /// [`crate::targets::TargetRequirement`] carries fn-pointer
    /// filters (so it can't be Hash/Eq/Serialize). Set when the
    /// pipeline pushes the choice; cleared when the response is
    /// applied (or on Concede).
    pub pending_target_requirements: Option<Vec<crate::targets::TargetRequirement>>,
    /// Companion slot to a pending [`crate::actions::ChoiceKind::YesNo`]
    /// emitted during cascade (CR 702.85). Populated by
    /// [`crate::effects::Effect::Cascade`] just before pushing the
    /// may-cast prompt. The dispatcher consumes it on response: yes →
    /// cast `hit` for free + bottom-shuffle `other_exiled`; no →
    /// bottom-shuffle the full exiled list (incl. `hit`) via the
    /// engine's seeded RNG.
    pub pending_cascade: Option<PendingCascade>,
    /// CR 603.3b-d — an APNAP-sorted batch waiting for stack placement.
    /// Plain abilities share the queue with modal and targeted abilities
    /// so pausing for a mode or target choice preserves the batch order.
    /// Drained by
    /// [`crate::engine::run_sba_and_triggers`].
    pub pending_trigger_queue: std::collections::VecDeque<crate::triggers::PendingTrigger>,
    /// CR 508.1g, 701.43d — the declared attackers whose controller may
    /// still exert them, in declaration order. Each is asked in turn
    /// through [`crate::actions::ChoiceKind::Exert`] before any player
    /// receives priority in the declare attackers step.
    pub pending_exerts: std::collections::VecDeque<ObjectId>,
    /// Last-known-information table (CR 603.10 / 400.7). When an
    /// object changes zones it becomes a new object with a new
    /// [`ObjectId`]; any ability that must "look back" at the
    /// pre-transition state (dies triggers, leaves-the-battlefield
    /// triggers, "exile the attacking creature" delayed triggers,
    /// replacement-effect classification) reads from this map keyed
    /// by the old id.
    ///
    /// Populated by [`Self::move_object_to_zone`] just before the
    /// arena swaps in the re-id'd object. Holds only the current
    /// sweep's moves: [`crate::engine::run_sba_and_triggers`] scans
    /// these entries as trigger sources, then retires them into
    /// [`Self::lki_held`] — one full SBA+trigger pass is the
    /// CR-mandated retention window for LKI used by triggers that
    /// watch zone changes. In id order, like the arena, since that scan
    /// decides the order the triggers go on the stack in.
    pub lki: BTreeMap<ObjectId, GameObject>,
    /// LKI snapshots from earlier sweeps, kept so an ability that
    /// triggered on a zone change can still read its source and the
    /// moved object when it is put on the stack and when it resolves
    /// (CR 608.2h): a dies trigger's source has left the battlefield
    /// by then. Never scanned for trigger sources. Read through
    /// [`Self::lki`] and [`Self::object_or_lki`]; released once the
    /// stack, the trigger queue and any parked resolution are all
    /// empty.
    pub lki_held: BTreeMap<ObjectId, GameObject>,
    /// A1.5bp: each permanent's characteristics after the layer system
    /// as it last existed on the battlefield, keyed by its battlefield
    /// id (CR 113.7a, 608.2h). Captured by [`Self::move_object_to_zone`]
    /// before the permanent's own source-bound effects expire, and kept
    /// beside the raw snapshot, which stays the printed object: re-entry
    /// and printed reads use that one, and its counters are never applied
    /// a second time. Lives exactly as long as the raw snapshot does.
    /// Read through [`Self::last_known_characteristics`].
    pub(crate) departed_characteristics: HashMap<ObjectId, crate::objects::Characteristics>,
    /// What permanents that leave together (a state-based sweep, a board
    /// wipe) are, computed ahead, so each capture shows the board as it
    /// stood before the first of them moved. Filled and emptied by
    /// [`Self::departing_together`]; a staged entry whose permanent stays
    /// (regenerated, replaced) is dropped unused.
    pub(crate) staged_departures: HashMap<ObjectId, StagedDeparture>,
    /// A layer 2 effect started or ended while permanents were leaving
    /// together: control is worked out again when the last of them has left
    /// ([`Self::refresh_control`]).
    pub(crate) control_is_stale: bool,
    /// CR 606.3 — the set of planeswalkers whose controller has
    /// activated a loyalty ability this turn. Each PW can have at most
    /// one loyalty ability activated by its controller per turn; this
    /// tracks that. Cleared in [`crate::turn::TurnState::start_next_turn`]
    /// (via [`crate::engine::step`]'s turn-start hook). Keyed by the
    /// PW's live `ObjectId` — zone changes re-id the object (CR 400.7),
    /// so a PW that leaves and re-enters the battlefield is a new
    /// entry for this set.
    pub loyalty_activated_this_turn: crate::collections::HashSet<ObjectId>,
    /// CR 602.5d — (object, flat ability index) pairs whose "Activate
    /// only once each turn" ability has been activated this turn
    /// (`ActivationCost::once_per_turn`). Cleared at the turn boundary
    /// beside [`Self::loyalty_activated_this_turn`]; keyed by live
    /// `ObjectId`, so a zone round-trip re-ids the object and resets
    /// the allowance (CR 400.7).
    pub abilities_activated_this_turn: crate::collections::HashSet<(ObjectId, usize)>,
    /// `event_log` index recording where the current turn's events
    /// begin. Set on `TurnBegins` emission; consulted by per-turn
    /// `script::*_this_turn` helpers to scan only the live turn's
    /// slice instead of the full game log. Resilient to mid-game
    /// snapshot resets (defaults to 0 = scan-all).
    pub turn_event_log_start: usize,
    /// The objects behind this turn's events, cleared as the next turn begins.
    pub(crate) turn_history: TurnHistory,
    /// The value [`Self::turn_event_log_start`] held during the
    /// PREVIOUS turn — i.e. the event-log index where last turn began.
    /// Lets `script::*_last_turn` helpers scan exactly last turn's
    /// slice (`event_log[prev_turn_event_log_start..turn_event_log_start]`),
    /// which the werewolf transform condition ("if no spells were cast
    /// last turn", "if a player cast two or more spells last turn") and
    /// the CR 726.4 day/night transition both need. `0` on turn one.
    pub prev_turn_event_log_start: usize,
    /// CR 726 — day/night. `Neither` until a card introduces it; flips
    /// at the start of each turn per CR 726.4 (day→night if the active
    /// player cast no spells last turn; night→day if any player cast
    /// two or more). Queried by `conditions::it_is_day`/`it_is_night`.
    pub day_night: crate::turn::DayNight,
    /// CR 701.49 — companion slot to a pending [`crate::actions::ChoiceKind::YesNo`]
    /// emitted by [`crate::effects::Effect::Discover`]. On `yes` the
    /// dispatcher casts `hit` for free; on `no` it moves `hit` to
    /// `hand`. Either path also re-bottoms `other_exiled` in seeded-
    /// random order. Set just before the YesNo prompt; consumed by
    /// the dispatcher on response.
    pub pending_discover: Option<PendingDiscover>,
    /// CR 727 — loop detection. A bounded FIFO of recent settled-state
    /// fingerprints, captured once per [`crate::engine::step`]. The
    /// fingerprint is object-id-INDEPENDENT (keyed on card identity /
    /// name, not object id) because a loop re-mints permanents with fresh
    /// ids — an id-based hash would never recur. If one fingerprint recurs
    /// [`crate::engine::LOOP_DRAW_THRESHOLD`] times inside the window, the
    /// game is in an unbroken loop of (effectively mandatory) actions that
    /// no agent has broken → the engine ends it as a draw (CR 727.2/.3).
    /// `turn_number` is part of the fingerprint, so a progressing game
    /// never exactly recurs (it decks out instead) — no false positives.
    pub loop_fingerprints: std::collections::VecDeque<u64>,
}

/// Parked discover state between exile-and-prompt and the YesNo
/// response. See [`GameState::pending_discover`].
#[derive(Clone, Debug)]
pub struct PendingDiscover {
    pub controller: PlayerId,
    pub hit: ObjectId,
    pub other_exiled: Vec<ObjectId>,
}

/// Parked cascade state between exile-and-prompt and the YesNo
/// response. See [`GameState::pending_cascade`] for semantics.
#[derive(Clone, Debug)]
pub struct PendingCascade {
    pub controller: PlayerId,
    /// The card currently offered to cast for free. On yes-response,
    /// cast via the free-cast path; on no-response, joins
    /// `other_exiled` in the bottom shuffle.
    pub hit: ObjectId,
    /// The lands (and any other cards) exiled before the hit. These
    /// always go to the bottom in seeded-random order regardless of
    /// the may-cast answer.
    pub other_exiled: Vec<ObjectId>,
}

impl GameState {
    /// Build an empty game skeleton with `num_players` players, each at the
    /// default starting life. No decks, no hands, no objects — those are
    /// populated by `engine::new_game` (Task #20). Use this for unit tests
    /// and as the base for more specialized setups.
    ///
    /// Uses [`FormatConfig::standard_2026`] for starting life, hand sizes,
    /// and mulligan rule. Callers wanting a different format should call
    /// [`Self::with_format`] or [`crate::engine::new_game_with_format`].
    pub fn new(num_players: u8, rng_seed: u64) -> Self {
        Self::with_format(num_players, rng_seed, FormatConfig::standard_2026())
    }

    /// Like [`Self::new`] but with an explicit format. Honors
    /// `format.starting_life` when constructing each player.
    pub fn with_format(num_players: u8, rng_seed: u64, format: FormatConfig) -> Self {
        assert!(num_players >= 1, "a game needs at least one player");
        let starting_life = format.starting_life;
        let players = (0..num_players)
            .map(|id| PlayerState::new(id, starting_life))
            .collect();
        Self {
            players,
            stack: Vec::new(),
            objects: ObjectArena::new(),
            turn: TurnState::new_initial(/*active=*/ 0),
            priority: PriorityState::new(/*player=*/ 0),
            combat: None,
            continuous_effects: Default::default(),
            char_cache: Default::default(),
            replacement_effects: Vec::new(),
            replacement_controllers: HashMap::default(),
            printed_replacement_tags: HashMap::default(),
            delayed_triggers: Vec::new(),
            triggers_fired_this_turn: TriggerLedger::default(),
            triggers_fired_this_game: TriggerLedger::default(),
            done_this_turn: DoneLedger::default(),
            timestamp_counter: 0,
            trigger_event_cursor: 0,
            captured_attachment_triggers: Vec::new(),
            format,
            rng_seed,
            storm_count: 0,
            pending_target_requirements: None,
            pending_cascade: None,
            pending_trigger_queue: std::collections::VecDeque::new(),
            pending_exerts: std::collections::VecDeque::new(),
            next_object_id: FIRST_OBJECT_ID,
            result: None,
            event_log: Vec::new(),
            pending_choice: None,
            next_choice_id: 1,
            pending_resolution: None,
            entry_specs: HashMap::default(),
            pending_entry: None,
            entry_continuations: Default::default(),
            currently_resolving: None,
            currently_resolving_controller: None,
            currently_resolving_source: None,
            resolution_began_at: None,
            pending_choice_follow_up: None,
            lki: BTreeMap::new(),
            lki_held: BTreeMap::new(),
            departed_characteristics: HashMap::default(),
            staged_departures: HashMap::default(),
            control_is_stale: false,
            loyalty_activated_this_turn: crate::collections::HashSet::default(),
            abilities_activated_this_turn: crate::collections::HashSet::default(),
            turn_event_log_start: 0,
            turn_history: TurnHistory::default(),
            prev_turn_event_log_start: 0,
            day_night: crate::turn::DayNight::Neither,
            pending_discover: None,
            loop_fingerprints: std::collections::VecDeque::new(),
        }
    }

    // --- spec-match game constructors --------------------------------------
    //
    // The spec (Listing 40) expects `GameState::new_game(decks, registry,
    // seed) → Self` and `new_game_with_format(decks, format, registry,
    // seed) → Self` as the canonical game-starting constructors. These
    // delegate to the engine's game builders, discarding the initial
    // `EngineYield` since the spec shape returns state only. Callers
    // that want the yield (the normal path) should use
    // [`crate::engine::new_game`] / [`crate::engine::new_game_with_format`].

    /// Build and populate a full game from per-player decks of
    /// [`crate::types::CardId`]s, using [`crate::format::FormatConfig::standard_2026`].
    /// Opens with a mulligan decision for the active player.
    pub fn new_game(
        decks: Vec<Vec<crate::types::CardId>>,
        registry: &crate::registry::CardRegistry,
        seed: u64,
    ) -> Self {
        crate::engine::new_game(decks, registry, seed).0
    }

    /// Like [`Self::new_game`] but with an explicit
    /// [`crate::format::FormatConfig`].
    pub fn new_game_with_format(
        decks: Vec<Vec<crate::types::CardId>>,
        format: crate::format::FormatConfig,
        registry: &crate::registry::CardRegistry,
        seed: u64,
    ) -> Self {
        crate::engine::new_game_with_format(decks, format, registry, seed).0
    }

    // --- player access ------------------------------------------------------

    pub fn num_players(&self) -> u8 { self.players.len() as u8 }

    /// Bounds-checked read access to a player. Panics on an invalid id since
    /// that's a programming bug, not recoverable runtime state.
    pub fn player(&self, id: PlayerId) -> &PlayerState {
        self.players.get(id as usize)
            .unwrap_or_else(|| panic!("GameState::player({id}): out of range (num_players={})", self.num_players()))
    }

    /// The mulligans of `player` that count toward the cards they put on the
    /// bottom and toward the limit: all of them with two players, and all but
    /// the first with more (CR 103.5c).
    pub fn counted_mulligans(&self, player: PlayerId) -> u32 {
        let taken = self.player(player).mulligans_taken;
        if self.num_players() > 2 { taken.saturating_sub(1) } else { taken }
    }

    pub fn player_mut(&mut self, id: PlayerId) -> &mut PlayerState {
        let n = self.num_players();
        self.players.get_mut(id as usize)
            .unwrap_or_else(|| panic!("GameState::player_mut({id}): out of range (num_players={n})"))
    }

    /// Currently-active player (whose turn it is).
    pub fn active_player(&self) -> PlayerId { self.turn.active_player }

    /// Player who currently has priority.
    pub fn priority_player(&self) -> PlayerId { self.priority.player }

    /// Object-id-INDEPENDENT fingerprint of the settled game state, for
    /// CR-727 loop detection ([`Self::loop_fingerprints`]). Hashes turn
    /// structure + per-player scalars + a COMMUTATIVE (multiset) fold over
    /// battlefield/graveyard/exile objects keyed on
    /// (zone, name, controller, tapped, visible_face, counters) — NEVER on
    /// object id, since a loop re-mints permanents with fresh ids. Hand and
    /// library contribute size only (a draw is progress → size changes).
    /// The stack folds ordered by source name (order matters; ids don't).
    ///
    /// Only equality between fingerprints is ever read, so the hash itself
    /// is free to choose: Fx, with each object's (and each counter's) hash
    /// passed through the splitmix64 finalizer before the commutative sum,
    /// so the sum mixes every bit. One walk of the arena gathers the board
    /// fold and the hand and library sizes together.
    pub fn loop_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        use rustc_hash::FxHasher;
        fn mix(mut z: u64) -> u64 {
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        let mut h = FxHasher::default();
        // Turn structure — a real loop holds the same turn; progress moves it.
        self.turn.turn_number.hash(&mut h);
        self.turn.phase.hash(&mut h);
        self.turn.step.hash(&mut h);
        self.turn.active_player.hash(&mut h);
        self.priority.player.hash(&mut h);
        std::mem::discriminant(&self.day_night).hash(&mut h);
        // Per-player scalars (all id-independent).
        for p in &self.players {
            p.life.hash(&mut h);
            p.poison_counters.hash(&mut h);
            p.has_lost.hash(&mut h);
            p.has_drawn_from_empty_library.hash(&mut h);
        }
        // Hand and library sizes per player, and battlefield / graveyard /
        // exile as a commutative (multiset) fold so object id and
        // iteration order don't matter.
        let n = self.players.len();
        let mut sizes: Vec<(usize, usize)> = vec![(0, 0); n];
        let mut acc: u64 = 0;
        for o in self.objects.iter() {
            match o.zone {
                crate::zones::Zone::Hand(p) => {
                    if let Some(s) = sizes.get_mut(p as usize) { s.0 += 1; }
                    continue;
                }
                crate::zones::Zone::Library(p) => {
                    if let Some(s) = sizes.get_mut(p as usize) { s.1 += 1; }
                    continue;
                }
                crate::zones::Zone::Battlefield
                | crate::zones::Zone::Graveyard(_)
                | crate::zones::Zone::Exile => {}
                _ => continue,
            }
            let mut oh = FxHasher::default();
            std::mem::discriminant(&o.zone).hash(&mut oh);
            o.zone.owner().hash(&mut oh);
            o.characteristics.name.hash(&mut oh);
            o.controller.hash(&mut oh);
            o.is_tapped().hash(&mut oh);
            o.visible_face.hash(&mut oh);
            // Counters: commutative over the (kind, count) pairs (HashMap
            // order is non-deterministic).
            let mut ca: u64 = 0;
            for (k, v) in o.counters.iter() {
                let mut kh = FxHasher::default();
                k.hash(&mut kh);
                v.hash(&mut kh);
                ca = ca.wrapping_add(mix(kh.finish()));
            }
            ca.hash(&mut oh);
            acc = acc.wrapping_add(mix(oh.finish()));
        }
        for (hand, library) in &sizes {
            hand.hash(&mut h);
            library.hash(&mut h);
        }
        acc.hash(&mut h);
        // Stack: ordered by source NAME (ids change across a loop).
        for e in &self.stack {
            self.objects.get(e.source)
                .map(|o| o.characteristics.name)
                .hash(&mut h);
        }
        self.stack.len().hash(&mut h);
        self.pending_choice.is_some().hash(&mut h);
        mix(h.finish())
    }

    /// Iterator over every player id that is not `player`. In a 2-player
    /// game this yields exactly one opponent.
    pub fn opponents_of(&self, player: PlayerId) -> impl Iterator<Item = PlayerId> + '_ {
        (0..self.num_players()).filter(move |id| *id != player)
    }

    /// Convenience: in a 2-player game, the single opponent. Panics in
    /// games with a different player count.
    pub fn sole_opponent(&self, player: PlayerId) -> PlayerId {
        assert_eq!(self.num_players(), 2,
            "sole_opponent() only valid for 2-player games");
        if player == 0 { 1 } else { 0 }
    }

    // --- object id allocation ----------------------------------------------

    /// Return the next fresh [`ObjectId`] and advance the counter. Every new
    /// object (cards entering the game, tokens created, stack-entry copies)
    /// must be assigned an id this way so the arena stays consistent.
    pub fn allocate_object_id(&mut self) -> ObjectId {
        let id = self.next_object_id;
        self.next_object_id = self.next_object_id
            .checked_add(1)
            .expect("ObjectId counter overflow — 4 billion objects in one game?!");
        id
    }

    // --- object queries (delegate to the arena) ----------------------------

    pub fn objects_in_zone(&self, zone: Zone) -> impl Iterator<Item = &GameObject> + '_ {
        self.objects.objects_in_zone(zone)
    }

    pub fn objects_in_zone_kind(&self, kind: ZoneKind) -> impl Iterator<Item = &GameObject> + '_ {
        self.objects.objects_in_zone_kind(kind)
    }

    pub fn zone_count(&self, zone: Zone) -> usize {
        self.objects.count_in_zone(zone)
    }

    /// All objects in any graveyard. Useful for effects like "target card in
    /// any graveyard" / "until end of turn, each player casts spells from
    /// their graveyard."
    pub fn all_graveyards(&self) -> impl Iterator<Item = &GameObject> + '_ {
        self.objects.objects_in_zone_kind(ZoneKind::Graveyard)
    }

    /// Per-player life totals, in player-id order. Useful for the AI
    /// observation encoder.
    pub fn life_totals(&self) -> Vec<i32> {
        self.players.iter().map(|p| p.life).collect()
    }

    // --- last-known information (CR 603.10 / 400.7) ------------------------

    /// Snapshot `obj` into [`Self::lki`] under its current id. Called
    /// by [`Self::move_object_to_zone`] right before the object is
    /// removed from the arena and re-inserted under a fresh id.
    pub fn store_lki(&mut self, obj: GameObject) {
        self.lki.insert(obj.id, obj);
    }

    /// Fetch the LKI snapshot for `id`, if any, from this sweep's
    /// moves or from [`Self::lki_held`]. Used by trigger matching,
    /// replacement-effect classification, trigger resolution, and any
    /// other code path that needs the pre-transition characteristics
    /// of an object that has already moved zones.
    pub fn lki(&self, id: ObjectId) -> Option<&GameObject> {
        self.lki.get(&id).or_else(|| self.lki_held.get(&id))
    }

    /// Live arena entry first; LKI snapshot as fallback. Preferred
    /// lookup for code that doesn't care whether the object is still
    /// in its original zone or has moved on (e.g. dies-trigger scan).
    pub fn object_or_lki(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(id).or_else(|| self.lki(id))
    }

    /// CR 400.7j: "If an effect causes an object to move to a public zone,
    /// other parts of that effect can find that object." The object `old`
    /// became when the spell or ability now resolving moved it to the
    /// battlefield, a graveyard or exile, if that object is still there.
    ///
    /// `None` for an id that still names an object, for a card that went
    /// to a hand or a library, and for one that has left the zone it was
    /// moved to: it is a new object again there, even if it has come back
    /// (CR 400.7). `None` for a token, which cannot move again once it has
    /// left the battlefield (CR 111.8), and outside a resolution.
    pub(crate) fn moved_in_this_resolution(&self, old: ObjectId) -> Option<ObjectId> {
        let began = self.resolution_began_at?;
        if self.objects.get(old).is_some() { return None; }
        let (new, to) = self.event_log.get(began..)?.iter().find_map(|e| match e {
            GameEvent::ZoneChange { object_id, new_id, to, .. } if *object_id == old => Some((*new_id, *to)),
            _ => None,
        })?;
        let public = matches!(to, Zone::Battlefield | Zone::Graveyard(_) | Zone::Exile);
        self.objects.get(new).filter(|o| public && o.zone == to && !o.is_token).map(|o| o.id)
    }

    /// CR 400.7j, for what happens to a card once it is back: the permanent
    /// the card that was `old` is now, when the spell or ability now
    /// resolving moved it there, in one move ("return target creature card
    /// to the battlefield. It gains haste") or several ("exile target
    /// creature, then return it to the battlefield. It gains first strike").
    ///
    /// `None` for an id that still names an object; for a card that is
    /// anywhere but the battlefield; for a token, which does not come back
    /// (CR 111.8); outside a resolution; and for a card that left and came
    /// back in another resolution, which has no move in this one.
    pub(crate) fn became_this_resolution(&self, old: ObjectId) -> Option<ObjectId> {
        let began = self.resolution_began_at?;
        if self.objects.get(old).is_some() { return None; }
        let moves = self.event_log.get(began..)?;
        let mut at = old;
        // Each move gave the card a new id (CR 400.7): walk them to the
        // object that exists now.
        for _ in 0..moves.len() {
            let next = moves.iter().find_map(|e| match e {
                GameEvent::ZoneChange { object_id, new_id, .. } if *object_id == at => Some(*new_id),
                _ => None,
            })?;
            if next == at { return None; }
            at = next;
            if let Some(o) = self.objects.get(at) {
                return (o.zone == Zone::Battlefield && !o.is_token).then_some(at);
            }
        }
        None
    }

    /// The object a delayed ability made in this resolution is about, when
    /// its card has moved since the id was read: where one move left it
    /// ([`Self::moved_in_this_resolution`]), or the permanent it is now
    /// ([`Self::became_this_resolution`]).
    pub(crate) fn found_this_resolution(&self, old: ObjectId) -> Option<ObjectId> {
        self.moved_in_this_resolution(old).or_else(|| self.became_this_resolution(old))
    }

    /// Was the spell with stack id `spell` kicked (CR 702.33d)? Answered
    /// from the record made when it was cast, so it does not change when
    /// the spell is countered or resolves: the spell's object is then read
    /// as last known information, which is kept while anything that
    /// triggered beside it is still waiting. The permanent a kicked spell
    /// becomes has the same record under its own id. False for an id that
    /// was never a kicked spell.
    pub fn spell_was_kicked(&self, spell: ObjectId) -> bool {
        self.object_or_lki(spell).is_some_and(|o| o.kicked)
    }

    /// What `attachment` is attached to, or was when either of the two left
    /// the battlefield in this sweep (A1.5dp). An Equipment has come off a
    /// departed host by the time triggers are looked for, so that host is
    /// read from its own snapshot, which keeps what was attached to it. An
    /// Equipment that has moved on from a departed host yields both.
    pub(crate) fn hosts_of(&self, attachment: ObjectId) -> impl Iterator<Item = ObjectId> + '_ {
        let host = self.object_or_lki(attachment).and_then(|o| o.attached_to);
        host.into_iter().chain(self.lki.values()
            .filter(move |h| h.attachments.contains(&attachment) && Some(h.id) != host)
            .map(|h| h.id))
    }

    /// End this sweep's LKI window: move [`Self::lki`] into
    /// [`Self::lki_held`]. Called by
    /// [`crate::engine::run_sba_and_triggers`] once the sweep's
    /// trigger scan is done — one SBA-plus-trigger sweep is the
    /// retention window CR requires for leaves-the-battlefield
    /// triggers, but the abilities it found still read the snapshots.
    pub fn retire_lki(&mut self) {
        self.lki_held.append(&mut self.lki);
    }

    /// Drop [`Self::lki_held`] once nothing can read it: no stack
    /// entry, no queued trigger, no parked resolution or choice. The
    /// source of a delayed triggered ability that is still waiting is
    /// kept: a spell that resolved, or a permanent that left, is still
    /// what that ability is an ability of when it goes on the stack
    /// (CR 603.7d, 603.7e, 113.7a).
    pub fn release_held_lki(&mut self) {
        if self.stack_is_empty()
            && self.pending_trigger_queue.is_empty()
            && self.captured_attachment_triggers.is_empty()
            && self.pending_resolution.is_none()
            && self.pending_choice.is_none()
        {
            if self.delayed_triggers.is_empty() {
                self.lki_held.clear();
            } else if !self.lki_held.is_empty() {
                let waiting = &self.delayed_triggers;
                self.lki_held.retain(|id, _| waiting.iter().any(|t| t.source == *id));
            }
            // The effective snapshots go with the raw ones they sit
            // beside; this sweep's moves are still being read.
            if !self.departed_characteristics.is_empty() {
                let (lki, held) = (&self.lki, &self.lki_held);
                self.departed_characteristics.retain(|id, _| lki.contains_key(id) || held.contains_key(id));
                if self.continuous_effects.left_without_abilities() { self.forget_lost_abilities(); }
            }
        }
    }

    /// If no permanent is remembered any longer that left without its
    /// printed abilities, say so to the effect list.
    #[cold]
    fn forget_lost_abilities(&mut self) {
        if !self.departed_characteristics.values().any(|c| c.lost_printed_abilities) {
            self.continuous_effects.set_left_without_abilities(false);
        }
    }

    /// Clear both LKI tables. Called when the game ends.
    pub fn clear_lki(&mut self) {
        self.lki.clear();
        self.lki_held.clear();
        self.departed_characteristics.clear();
    }

    // --- effective characteristics at departure (A1.5bp) --------------------

    /// The characteristics `id` had, after the layer system, as it last
    /// existed on the battlefield (CR 113.7a, 608.2h): its power with its
    /// counters, an until-end-of-turn pump and every anthem in force at
    /// that moment. `None` for an object that is still where it was, that
    /// never left the battlefield, or whose snapshot has been released
    /// with the raw one; an illegal target's placeholder id has none.
    pub fn last_known_characteristics(
        &self, id: ObjectId,
    ) -> Option<&crate::objects::Characteristics> {
        self.departed_characteristics.get(&id)
    }

    /// Record `id`'s effective characteristics as it leaves the
    /// battlefield. Must run before anything about the departure changes
    /// the board: the permanent's own source-bound effects expire next.
    /// A capture staged by [`Self::departing_together`] is used as it is, and
    /// an Equipment or Aura that left first is on the permanent again for the
    /// raw snapshot taken next: they left at the same time.
    fn capture_departure(&mut self, id: ObjectId) {
        let chars = match self.staged_departures.remove(&id) {
            Some(StagedDeparture { characteristics, attachments, .. }) => {
                if self.objects.get(id).is_some_and(|o| o.attachments != attachments) {
                    self.objects.get_mut(id).expect("just read").attachments = attachments;
                }
                Some(characteristics)
            }
            None => self.compute_characteristics(id),
        };
        if let Some(chars) = chars {
            if chars.lost_printed_abilities { self.continuous_effects.set_left_without_abilities(true); }
            self.departed_characteristics.insert(id, chars);
        }
    }

    /// Run `moves`, which takes the permanents in `ids` off the
    /// battlefield one at a time, as the simultaneous departure it models.
    /// Each one's effective characteristics are computed first, against
    /// the board as it stands now, so a lord that happens to move first is
    /// still counted in the capture of a creature that moves after it
    /// (CR 704.3: state-based actions are performed simultaneously). A
    /// single departure needs no staging and pays for none.
    pub(crate) fn departing_together<R>(
        &mut self,
        ids: &[ObjectId],
        moves: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let staged = self.stage_departures(ids);
        let out = moves(self);
        self.unstage_departures(&staged);
        out
    }

    /// The first half of [`Self::departing_together`], for a caller whose
    /// moves span several steps: compute and hold the captures of the
    /// permanents in `ids` that are on the battlefield. Returns the ids
    /// it staged, to hand back to [`Self::unstage_departures`].
    pub(crate) fn stage_departures(&mut self, ids: &[ObjectId]) -> Vec<ObjectId> {
        let mut staged: Vec<ObjectId> = Vec::new();
        if ids.len() < 2 { return staged; }
        for &id in ids {
            if self.staged_departures.contains_key(&id) { continue; }
            let Some(o) = self.objects.get(id).filter(|o| o.zone.is_battlefield()) else { continue };
            let attachments = o.attachments.clone();
            if let Some(characteristics) = self.compute_characteristics(id) {
                let death_replacements = self.death_replacements(id);
                self.staged_departures.insert(id, StagedDeparture {
                    characteristics, attachments, death_replacements,
                });
                staged.push(id);
            }
        }
        staged
    }

    /// Drop the staged captures the moves did not use: a permanent that
    /// stayed keeps no capture of a departure that never happened.
    pub(crate) fn unstage_departures(&mut self, staged: &[ObjectId]) {
        for id in staged {
            self.staged_departures.remove(id);
        }
        if self.control_is_stale { self.refresh_control(); }
    }

    /// Untap `id`, honoring CR 122.1d stun counters ("If a permanent with a
    /// stun counter on it would become untapped, instead remove a stun counter
    /// from it").
    ///
    /// Returns `true` iff the permanent actually became untapped (emitting
    /// [`GameEvent::Untapped`]). If the permanent was tapped and had at least
    /// one [`crate::types::CounterKind::Stun`] counter, removes one stun
    /// counter, emits [`GameEvent::CounterRemoved`], leaves it tapped, and
    /// returns `false`. An already-untapped or absent object is a no-op
    /// returning `false` (no stun counter is removed).
    pub fn untap_object(&mut self, id: ObjectId) -> bool {
        let Some(obj) = self.objects.get(id) else { return false; };
        if !obj.is_tapped() {
            return false;
        }
        if obj.zone.is_battlefield()
            && obj.has_counter(crate::types::CounterKind::Stun)
        {
            let removed = self.objects.get_mut(id)
                .map_or(0, |o| o.remove_counters(crate::types::CounterKind::Stun, 1));
            if removed > 0 {
                self.emit(GameEvent::CounterRemoved {
                    object_id: id,
                    kind: crate::types::CounterKind::Stun,
                    count: removed,
                });
            }
            return false;
        }
        if self.objects.untap(id) {
            self.emit(GameEvent::Untapped { object_id: id });
            true
        } else {
            false
        }
    }

    // --- ETB lifecycle hook -------------------------------------------------

    /// Unified ETB lifecycle hook. Every code path that puts a fresh
    /// object onto the battlefield under a newly allocated id must
    /// call this just after the arena insert and just before the
    /// [`GameEvent::EntersBattlefield`] (or analogous) is emitted.
    ///
    /// Responsibilities, in this order:
    /// 1. Fold in ETB-event replacements
    ///    ([`crate::replacement::ReplacementKind::EtbTapped`],
    ///    [`crate::replacement::ReplacementKind::EtbWithCounters`])
    ///    gathered from [`Self::collect_etb_replacements`]. These
    ///    rewrite the entry itself — counters added, tap flag set.
    /// 2. Set summoning sickness for creatures and planeswalkers
    ///    (CR 302.1 / 306.5b).
    ///
    /// # Scope
    ///
    /// *Only* handles ETB-event replacements. Downstream replacements
    /// that fire on events produced BY the ETB (notably the counter-
    /// placement pipeline — Hardened Scales, Doubling Season, Winding
    /// Constrictor) belong to a separate hook tied to counter
    /// placement. See the `modular_plus_hardened_scales_yields_four_counters`
    /// test marker for the canonical trap.
    ///
    /// Card-inherent self-replacements (Modular's "enters with N
    /// counters", Clone's "enters as a copy", Battles' defense
    /// counters, Planeswalkers' starting loyalty) require per-card
    /// replacement effects to live on the `CardDefinition` — that's
    /// Phase 3 work and out of scope here.
    pub fn after_enter_battlefield(&mut self, id: ObjectId) {
        self.after_enter_battlefield_at(id, None);
    }

    /// [`Self::after_enter_battlefield`] with the entering permanent's
    /// timestamp already drawn, for permanents that enter together: their
    /// timestamps are given in APNAP order before any of them is finished
    /// (CR 613.7m). `None` draws the next one.
    pub(crate) fn after_enter_battlefield_at(&mut self, id: ObjectId, timestamp: Option<u64>) {
        self.after_enter_battlefield_with_options(id, timestamp, true);
    }

    /// [`Self::after_enter_battlefield`] for a host that puts a whole board
    /// down at once, as a scenario's setup does: the permanent's printed
    /// replacement effects wait for the host to call
    /// [`Self::install_printed_replacements`] once every permanent is down,
    /// so that one of them does not change how the next is placed (A1.5ij).
    pub fn after_placed_on_battlefield(&mut self, id: ObjectId) {
        self.after_enter_battlefield_with_options(id, None, false);
    }

    /// Core of [`Self::after_enter_battlefield_at`]. Batch entries pass
    /// `install_replacements = false` and install every entrant's printed
    /// replacements together once the whole batch has entered (CR 614.12 —
    /// permanents entering simultaneously do not apply their replacement
    /// effects to one another's entry).
    pub(crate) fn after_enter_battlefield_with_options(
        &mut self,
        id: ObjectId,
        timestamp: Option<u64>,
        install_replacements: bool,
    ) {
        // A1.5br: the permanent gets its timestamp (CR 613.7d) and its
        // printed statics here, the one hook every entry route runs, so
        // they exist before any state-based action or priority.
        self.stamp_object(id, timestamp);
        self.install_printed_statics(id);
        let replacements = self.collect_etb_replacements(id);
        // Route ETB-event counter placement through the counter-placement
        // pipeline so downstream replacements (Hardened Scales et al.) can
        // intercept. This is the Modular + Hardened Scales handoff.
        for (kind, count) in replacements.additional_counters {
            self.place_counters(
                crate::replacement::CounterTarget::Object(id), kind, count);
        }
        // CR 113.3c — a planeswalker entering the battlefield places
        // Loyalty counters equal to its printed loyalty. Routed through
        // `place_counters` so replacement effects (Doubling Season on
        // PW ETB counters, etc.) compose. Phase 2-A gap closed — the
        // previous "Phase 3" comment referred to cost-contingent
        // loyalty (Nissa, Steward of Elements), which is still
        // deferred; vanilla printed-loyalty PWs work now.
        let base_loyalty = self.objects.get(id)
            .and_then(|o| o.characteristics.loyalty);
        if let Some(n) = base_loyalty {
            if n > 0 {
                self.place_counters(
                    crate::replacement::CounterTarget::Object(id),
                    crate::types::CounterKind::Loyalty,
                    n as u32);
            }
        }
        if let Some(obj) = self.objects.get_mut(id) {
            if replacements.enter_tapped {
                obj.tap();
            }
            // CR 302.6: every permanent that comes under its controller's
            // control is marked; the checks read the mark only while the
            // permanent is a creature, so a land animated or a Vehicle crewed
            // the turn it entered can't attack or use {T} abilities (A1.5x).
            obj.status.summoning_sick = true;
        }
        // A1.5ec: install printed replacement statics synchronously after the
        // permanent's own entry replacements finish (CR 614.12 — a permanent's
        // general replacement does not modify its own entry, but is live
        // before SBAs, ETB triggers, or priority).
        if install_replacements {
            self.install_printed_replacements(id);
        }
    }

    // --- zone changes --------------------------------------------------------

    /// Move `id` from its current zone to `destination`. Handles the
    /// full event cascade per CR 400.7:
    /// - emits [`GameEvent::LeavesBattlefield`] if coming off the field
    /// - emits [`GameEvent::ZoneChange`] carrying both the old id and
    ///   the freshly allocated `new_id`
    /// - emits one of [`GameEvent::Dies`] /
    ///   [`GameEvent::PutIntoGraveyard`] / [`GameEvent::Exiled`] /
    ///   [`GameEvent::EntersBattlefield`] as appropriate
    /// - snapshots the pre-move object into [`Self::lki`] under the old
    ///   id so dies-triggers and leaves-battlefield triggers can look
    ///   back at its characteristics
    /// - resets transient per-zone fields (counters, damage, tapped,
    ///   attachments) via [`crate::objects::GameObject::reset_on_zone_change`]
    ///
    /// Per CR 400.7 the object becomes a new object with a fresh
    /// [`ObjectId`] when it changes zones. This function performs that
    /// re-id and returns the new id. Events about something *leaving*
    /// (`LeavesBattlefield`, `Dies`, `ZoneChange::object_id`) carry
    /// the OLD id; events about something *arriving*
    /// (`EntersBattlefield`, `PutIntoGraveyard`, `Exiled`,
    /// `ZoneChange::new_id`) carry the NEW id.
    ///
    /// Returns `None` if `id` doesn't exist or is already in
    /// `destination` (no move happened). Otherwise returns `Some(new_id)`.
    /// This is the canonical zone-mover — combat, effects, and SBAs
    /// all route through it.
    pub fn move_object_to_zone(
        &mut self,
        id: ObjectId,
        destination: Zone,
        cause: crate::events::MoveCause,
    ) -> Option<ObjectId> {
        let from = self.objects.get(id)?.zone;
        if from == destination { return None; }
        if self.pending_choice.is_some() {
            self.entry_continuations.push_back(crate::entry::EntryContinuation::Move { id, destination, cause });
            return None;
        }
        if destination == Zone::Battlefield {
            let controller = self.objects.get(id)?.controller;
            return self.enter_battlefield(crate::entry::BattlefieldEntry::new(id, controller, cause));
        }

        // A1.5p: an effect that moves a spell off the stack (Venser's
        // bounce, Subtlety's tuck) takes its stack entry with it, so no
        // stranded entry is left to resolve, and the card leaves as the
        // whole card. Resolution and countering pop the entry before they
        // move the card, so they never reach this.
        if from == Zone::Stack {
            let pos = self.stack.iter().position(|e| e.id == id && e.is_spell());
            if let Some(entry) = pos.map(|p| self.stack.remove(p)) {
                if let Some(obj) = self.objects.get_mut(id) {
                    if let Some(pre) = entry.pre_adventure_characteristics {
                        obj.characteristics = pre;
                    }
                    if let Some(pre_split) = entry.pre_split_characteristics {
                        obj.characteristics = pre_split;
                        obj.visible_face = 0;
                    }
                }
            }
        }

        // CR 707.10a / CR 704.5e — a copy of a spell ceases to exist if moved
        // off the stack to any zone other than the battlefield (e.g. bounce or
        // exile of a copied spell).
        if destination != Zone::Stack
            && !destination.is_battlefield()
            && self.objects.get(id).is_some_and(|o| o.is_spell_copy)
        {
            self.cease_spell_copy(id);
            return None;
        }

        let mut was_creature_or_pw = false;
        let from_battlefield = from.is_battlefield();
        let to_graveyard = matches!(destination, Zone::Graveyard(_));
        let to_exile = destination.is_exile();

        if from_battlefield {
            // A1.5bp: the effective characteristics are taken first, while
            // every effect that shaped them is still in force.
            self.capture_departure(id);
            // Read from the capture: what made it a creature may have left
            // just before, in the same simultaneous departure (CR 704.3).
            was_creature_or_pw = self.last_known_characteristics(id)
                .is_some_and(|c| c.types.is_creature() || c.types.is_planeswalker());
            self.emit(GameEvent::LeavesBattlefield {
                object_id: id, destination,
            });
            // Expire continuous effects sourced from this object with
            // Duration::WhileSourceOnBattlefield. CR 611.2e: effects
            // that reference a permanent's presence end when that
            // permanent leaves the battlefield. Without this hook,
            // anthems, Pacifism-style "can't attack" effects, and
            // other source-bound effects persist past their source's
            // death — surfaced by the Glorious Anthem integration
            // test when the enchantment was sent to the graveyard
            // but its +1/+1 stayed on the board.
            self.expire_effects_from_source(id);
            // The same for its replacement effects (A1.5ab): a Hardened
            // Scales that has left stops adding counters.
            self.expire_replacements_from_source(id);
        }

        let (new_id, from) = self.swap_to_zone_reid(id, destination)?;
        if from_battlefield { self.forget_control_of(id); }

        self.emit(GameEvent::ZoneChange {
            object_id: id, from, to: destination, new_id, cause,
        });
        if from_battlefield && to_graveyard && was_creature_or_pw {
            self.emit(GameEvent::Dies { object_id: id });
        }
        if to_graveyard {
            self.emit(GameEvent::PutIntoGraveyard { object_id: new_id, from });
        } else if to_exile {
            self.emit(GameEvent::Exiled { object_id: new_id, from });
        }

        // O-ring release (CR 610.3): a permanent that leaves the
        // battlefield immediately returns everything it was holding
        // in exile via [`crate::effects::Effect::ExileUntilSourceLeaves`]
        // — no stack, owner's control. `id` is the jailer's
        // battlefield id, which is what the linked objects recorded.
        // Stage the released cards together: every entry choice precedes
        // the batch, and each re-id clears the old exile link.
        if from_battlefield {
            let jailed: Vec<ObjectId> = self.objects.iter()
                .filter(|o| o.zone.is_exile() && o.exiled_with == Some(id))
                .map(|o| o.id)
                .collect();
            let requests = jailed.into_iter().filter_map(|jailed_id| {
                let owner = self.objects.get(jailed_id)?.owner;
                Some(crate::entry::BattlefieldEntry::new(
                    jailed_id, owner, crate::events::MoveCause::SpellResolution))
            }).collect();
            self.enter_battlefield_batch(requests);
        }

        Some(new_id)
    }

    /// CR 726.4 — flip day/night at the start of a turn based on last
    /// turn's spell activity. No-op while `Neither` (day/night hasn't
    /// been introduced). Day→Night when no spells were cast during the
    /// previous turn; Night→Day when some player cast two or more.
    /// Reads the just-ended turn's event slice
    /// (`event_log[prev_turn_event_log_start..turn_event_log_start]`),
    /// so call it at turn-begin right after the log markers advance.
    pub fn apply_day_night_transition(&mut self) {
        use crate::turn::DayNight;
        if self.day_night == DayNight::Neither {
            return;
        }
        let start = self.prev_turn_event_log_start.min(self.event_log.len());
        let end = self.turn_event_log_start.min(self.event_log.len());
        if start > end {
            return;
        }
        let mut total = 0u32;
        let mut counts: crate::collections::HashMap<PlayerId, u32> = Default::default();
        let mut max_by_player = 0u32;
        for ev in &self.event_log[start..end] {
            if let crate::events::GameEvent::SpellCast { controller, .. } = ev {
                total += 1;
                let c = counts.entry(*controller).or_insert(0);
                *c += 1;
                max_by_player = max_by_player.max(*c);
            }
        }
        self.day_night = match self.day_night {
            DayNight::Day if total == 0 => DayNight::Night,
            DayNight::Night if max_by_player >= 2 => DayNight::Day,
            other => other,
        };
    }

    /// Discard a single card from `player`'s hand. Routes through the
    /// Madness replacement (CR 702.34a): if the card has the Madness
    /// keyword, it moves to exile with `madness_pending=true`
    /// instead of going to the graveyard, opening a cast window via
    /// [`crate::actions::CastModifier::Madness`]. Non-madness cards
    /// go to graveyard as usual.
    ///
    /// Emits [`GameEvent::Discarded`] referencing the pre-move id
    /// regardless of the destination (trigger filters compare against
    /// the LKI snapshot, which is pinned at the old id).
    ///
    /// DEBT (Phase 2 simplification): the player is assumed to
    /// always elect madness-exile when available. CR 702.34a is
    /// actually optional on the player's side — if they'd rather
    /// send the card to the graveyard (to enable a graveyard-matters
    /// effect, say), they may decline. Real agent choice lives with
    /// the broader replacement-effect decision work.
    pub fn discard_object(
        &mut self,
        player: crate::types::PlayerId,
        id: ObjectId,
        cause: crate::events::MoveCause,
    ) -> Option<ObjectId> {
        let has_madness = self.effective_keywords(id).iter()
            .any(|kw| matches!(kw, crate::effects::KeywordAbility::Madness(_)));
        let new_id = if has_madness {
            let nid = self.move_object_to_zone(id, Zone::Exile, cause);
            if let Some(nid) = nid {
                if let Some(obj) = self.objects.get_mut(nid) {
                    obj.madness_pending = true;
                }
            }
            nid
        } else {
            self.move_object_to_zone(id, Zone::Graveyard(player), cause)
        };
        self.emit(GameEvent::Discarded { player, object_id: id });
        new_id
    }

    /// Arena re-id core shared by [`Self::move_object_to_zone`] and
    /// [`crate::stack::GameState::finalize_resolved_spell`] (and any
    /// other future path that performs a CR 400.7 zone transition
    /// needing a fresh [`ObjectId`]).
    ///
    /// Responsibilities:
    /// - pull the object out of the arena under the old id
    /// - scrub bidirectional attachment links that referenced the old id
    /// - drop the old id from the owning library's ordering (if leaving
    ///   a library)
    /// - snapshot the pre-move object into [`Self::lki`]
    /// - allocate a fresh id, reset per-zone fields, and re-insert
    /// - append the new id to the destination library's ordering (if
    ///   entering a library)
    /// - reset controller to owner when the destination is NOT the
    ///   battlefield; for battlefield destinations the caller is
    ///   responsible for setting the post-move controller before the
    ///   [`Self::after_enter_battlefield`] hook runs
    ///
    /// Does NOT emit events and does NOT call
    /// [`Self::after_enter_battlefield`] — event emission and the ETB
    /// hook are caller-specific (spell-cast was_cast, token creation,
    /// etc.). Returns `(new_id, from_zone)` or `None` if the object
    /// doesn't exist or already is in `destination`.
    /// CR 707.10a / CR 704.5e — a copy of a spell ceases to exist when it
    /// leaves the stack for any zone other than the battlefield. Snapshots
    /// LKI under its stack id and removes it from the arena without placing
    /// a card into any zone.
    pub(crate) fn cease_spell_copy(&mut self, id: ObjectId) {
        if let Some(obj) = self.objects.remove(id) {
            if let Zone::Library(p) = obj.zone {
                self.player_mut(p).library_top_to_bottom.retain(|&o| o != id);
            }
            self.store_lki(obj);
        }
    }

    /// Low-level zone move with CR 400.7 re-id. Removes `id` from its
    /// source zone, snapshots LKI, inserts at `destination` with a fresh id.
    pub(crate) fn swap_to_zone_reid(
        &mut self,
        id: ObjectId,
        destination: Zone,
    ) -> Option<(ObjectId, Zone)> {
        let from = self.objects.get(id)?.zone;
        if from == destination { return None; }

        if let Zone::Library(p) = from {
            let lib = &mut self.player_mut(p).library_top_to_bottom;
            lib.retain(|&o| o != id);
        }

        let mut obj = self.objects.remove(id)
            .expect("swap_to_zone_reid: object vanished between lookup and remove");

        // Attachments are maintained bidirectionally; if this object
        // had an `attached_to`, `reset_on_zone_change` clears it but
        // the target's `attachments` vec still references the old id.
        // Clean that up before we lose the old id.
        if let Some(host) = obj.attached_to {
            if let Some(host_obj) = self.objects.get_mut(host) {
                host_obj.attachments.retain(|&a| a != id);
            }
        }
        // What is attached to this object stays attached, to an id that is
        // gone, until state-based actions are checked: an Aura is put into
        // the graveyard then, and anything else comes off (CR 704.5m,
        // 704.5n).
        self.store_lki(obj.clone());

        let new_id = self.allocate_object_id();
        obj.id = new_id;
        obj.zone = destination;
        obj.reset_on_zone_change();
        // CR 712.2b — multi-face card reverts to front-face
        // characteristics in zones other than stack and battlefield.
        // The pre-swap chars were snapshotted onto the object at the
        // moment the back face was committed (MDFC back-face cast or
        // land play); here we restore them on the way out and clear
        // the snapshot so a subsequent stack/battlefield entry
        // starts fresh. Stack→battlefield and hand→stack transitions
        // skip the revert — the engaged face stays live while the
        // card is on the stack or battlefield.
        if destination != Zone::Stack && !destination.is_battlefield() {
            if let Some(default_chars) = obj.default_face_characteristics.take() {
                obj.characteristics = default_chars;
                obj.visible_face = 0;
            }
        }
        // Controller reverts to owner everywhere except the
        // battlefield (CR 110.2a). Callers that want a specific
        // battlefield controller set it on the returned new_id
        // before calling [`Self::after_enter_battlefield`].
        if !destination.is_battlefield() {
            obj.controller = obj.owner;
        }
        self.objects.insert(obj);

        if let Zone::Library(p) = destination {
            self.player_mut(p).library_top_to_bottom.push(new_id);
        }

        Some((new_id, from))
    }

    // --- library ordering / drawing ----------------------------------------

    /// Top card of `player`'s library, if any.
    pub fn top_of_library(&self, player: PlayerId) -> Option<ObjectId> {
        self.player(player).library_top_to_bottom.first().copied()
    }

    /// Draw the top card of `player`'s library into their hand, emit
    /// [`GameEvent::DrawCard`], and return the id drawn. If the library
    /// is empty, sets the player's [`has_drawn_from_empty_library`]
    /// flag (CR 704.5b) and returns `None`.
    ///
    /// [`has_drawn_from_empty_library`]: PlayerState::has_drawn_from_empty_library
    pub fn draw_one_card(&mut self, player: PlayerId) -> Option<ObjectId> {
        let top = self.player_mut(player).library_top_to_bottom.first().copied();
        match top {
            Some(id) => {
                self.move_object_to_zone(
                    id, Zone::Hand(player), crate::events::MoveCause::Draw);
                self.emit(GameEvent::DrawCard { player, object_id: id });
                Some(id)
            }
            None => {
                self.player_mut(player).has_drawn_from_empty_library = true;
                None
            }
        }
    }

    /// Put `id` on top of `player`'s library. The object must already be
    /// in `Zone::Library(player)` — call [`move_object_to_zone`] first
    /// if coming from elsewhere, then reorder with this helper.
    ///
    /// [`move_object_to_zone`]: Self::move_object_to_zone
    pub fn put_on_top_of_library(&mut self, id: ObjectId, player: PlayerId) {
        let lib = &mut self.player_mut(player).library_top_to_bottom;
        lib.retain(|&o| o != id);
        lib.insert(0, id);
    }

    /// Put `id` on the bottom of `player`'s library.
    pub fn put_on_bottom_of_library(&mut self, id: ObjectId, player: PlayerId) {
        let lib = &mut self.player_mut(player).library_top_to_bottom;
        lib.retain(|&o| o != id);
        lib.push(id);
    }

    /// Allocate a fresh id for a [`crate::actions::PendingChoice`]. Every
    /// pushed pending choice gets a monotonically increasing id so
    /// stale agent replies are rejected by the engine.
    pub fn allocate_choice_id(&mut self) -> u64 {
        let id = self.next_choice_id;
        self.next_choice_id = self.next_choice_id.checked_add(1)
            .expect("choice id counter overflowed u64");
        id
    }

    /// Push a new pending choice. Panics if one is already pending —
    /// the single-slot invariant must be upheld by the effect code.
    /// Mana value of `obj` (CR 202.3): its mana cost's, except that a
    /// spell on the stack counts each `{X}` as the value chosen for it
    /// (CR 202.3e), so a Disintegrate cast for five has mana value six.
    pub fn mana_value_of(&self, obj: &crate::objects::GameObject) -> u32 {
        let Some(cost) = obj.characteristics.mana_cost.as_ref() else { return 0 };
        if obj.zone == Zone::Stack {
            // A spell that has left the stack keeps the X it was cast for.
            let x = self.stack.iter().find(|e| e.id == obj.id).and_then(|e| e.x_value)
                .or_else(|| self.turn_history.casts.get(&obj.id).and_then(|c| c.x_value));
            if let Some(x) = x {
                return cost.mana_value_with_x(x);
            }
        }
        cost.mana_value()
    }

    /// CR 701.43a — `player` exerts `object`: it won't untap during that
    /// player's next untap step. A permanent already exerted by that
    /// player keeps the one effect (CR 701.43b), and another player's
    /// exert stays in place beside it; it is exerted again all the same,
    /// so "when you do" abilities trigger.
    pub fn exert(&mut self, object: ObjectId, player: PlayerId) {
        let Some(obj) = self.objects.get_mut(object) else { return };
        obj.mark_exerted_by(player);
        self.emit(GameEvent::Exerted { object_id: object, player });
    }

    /// Does the permanent `id` have "you may exert this creature as it
    /// attacks" now? The ability is its card's
    /// ([`crate::registry::CardDefinition::exert_as_attacks`]), and a
    /// permanent has it only while it has its abilities: not while face
    /// down (CR 708.2), not once it has lost its printed abilities, and not
    /// under a "loses all abilities" effect aimed at it (CR 613.1f). A
    /// filtered loss is not read here, as it is not for printed statics; no
    /// registered card installs one.
    pub fn has_exert_as_it_attacks(
        &self, id: ObjectId, registry: &crate::registry::CardRegistry,
    ) -> bool {
        self.objects.get(id).is_some_and(|o| {
            !o.status.face_down
                && registry.get(o.card_id).is_some_and(|d| d.exert_as_attacks)
        }) && !self.has_lost_all_abilities(id) && self.has_printed_abilities(id)
    }

    /// Ask about the next attacker that may be exerted, if one is left.
    /// Nothing happens between the declaration and these questions, so
    /// each queued attacker is still attacking.
    pub(crate) fn prompt_next_exert(&mut self) {
        while let Some(attacker) = self.pending_exerts.pop_front() {
            let Some(controller) = self.objects.get(attacker)
                .map(|o| o.controller) else { continue };
            self.push_pending_choice(
                controller,
                crate::actions::ChoiceContext::Other,
                crate::actions::ChoiceKind::Exert { attacker });
            return;
        }
    }

    pub fn push_pending_choice(
        &mut self,
        choosing_player: PlayerId,
        context: crate::actions::ChoiceContext,
        kind: crate::actions::ChoiceKind,
    ) -> u64 {
        assert!(self.pending_choice.is_none(),
            "push_pending_choice: a choice is already pending (single-slot)");
        let id = self.allocate_choice_id();
        self.pending_choice = Some(crate::actions::PendingChoice {
            id, choosing_player, context, kind,
        });
        id
    }

    /// Deterministically shuffle `player`'s library using the engine's
    /// seeded RNG, advancing the seed so subsequent shuffles differ.
    /// Emits [`GameEvent::LibraryShuffled`].
    pub fn shuffle_library(&mut self, player: PlayerId) {
        use rand::seq::SliceRandom;
        use rand::SeedableRng;
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(
            self.rng_seed.wrapping_add(player as u64));
        self.rng_seed = self.rng_seed
            .wrapping_add(1)
            .wrapping_mul(self.turn.turn_number.max(1) as u64);
        let lib = &mut self.player_mut(player).library_top_to_bottom;
        lib.shuffle(&mut rng);
        self.emit(GameEvent::LibraryShuffled { player });
    }

    /// CR 701.8d — discard `n` cards chosen AT RANDOM from `player`'s hand,
    /// using the engine's seeded RNG (and advancing the seed so repeated
    /// random discards differ). Discards fewer than `n` only when the hand
    /// is smaller. Each card routes through [`Self::discard_object`]
    /// (Madness-aware). Returns the discarded ids. Used by the
    /// "Discard a card at random:" activation cost
    /// ([`crate::registry::ActivationCost::discard_random`]).
    pub fn discard_at_random(&mut self, player: PlayerId, n: u32) -> Vec<ObjectId> {
        use rand::seq::SliceRandom;
        use rand::SeedableRng;
        let mut ids: Vec<ObjectId> = self.objects
            .objects_in_zone(Zone::Hand(player)).map(|o| o.id).collect();
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(
            self.rng_seed.wrapping_add(0x9E37_79B9).wrapping_add(player as u64));
        self.rng_seed = self.rng_seed
            .wrapping_add(1)
            .wrapping_mul(self.turn.turn_number.max(1) as u64);
        ids.shuffle(&mut rng);
        ids.truncate((n as usize).min(ids.len()));
        for id in &ids {
            self.discard_object(player, *id, crate::events::MoveCause::Cost);
        }
        ids
    }

    // --- events -------------------------------------------------------------

    /// Append an event to the log. The trigger matcher picks events up from
    /// here; replay reconstructs the game from the same sequence.
    pub fn emit(&mut self, event: GameEvent) {
        self.event_log.push(event);
        self.record_turn_history();
        self.capture_attachment_triggers();
    }

    /// Keep what the event just logged is about in [`Self::turn_history`]. The
    /// object is still in the arena at each of these events: a permanent
    /// leaves after its `LeavesBattlefield`. The event is in the log first,
    /// because computing characteristics may read it and caches what it finds
    /// ([`crate::char_cache`]). A spell is recorded by
    /// [`Self::emit_spell_cast`], which knows its `{X}`.
    fn record_turn_history(&mut self) {
        match self.event_log.last() {
            Some(&GameEvent::CreatureAttacks { attacker, .. }) => {
                if let Some(o) = self.objects.get(attacker) {
                    self.turn_history.attackers.insert(attacker, o.controller);
                }
            }
            Some(&GameEvent::EntersBattlefield { object_id, .. }) => {
                if let Some(o) = self.computed_object(object_id) {
                    self.turn_history.entries.insert(object_id, o);
                }
            }
            Some(&GameEvent::LeavesBattlefield { object_id, .. }) => {
                if let Some(o) = self.computed_object(object_id) {
                    self.turn_history.departures.insert(object_id, o);
                }
                if let Some(c) = &self.combat {
                    let blocking = c.is_blocker(object_id);
                    let alone = if blocking { c.blockers.iter().all(|b| b.object_id == object_id) }
                        else { c.attackers.iter().all(|a| a.object_id == object_id) };
                    if blocking || c.is_attacker(object_id) {
                        self.turn_history.left_combat.insert(object_id, LeftCombat { blocking, alone });
                    }
                }
            }
            _ => {}
        }
    }

    /// `id` as it stands now, carrying its computed characteristics: a
    /// Changeling is every creature type. One that is leaving the battlefield
    /// has the characteristics captured for its departure.
    pub(crate) fn computed_object(&self, id: ObjectId) -> Option<std::sync::Arc<GameObject>> {
        let mut object = self.objects.get(id)?.clone();
        let chars = self.last_known_characteristics(id).cloned()
            .or_else(|| self.compute_characteristics(id));
        if let Some(chars) = chars { object.characteristics = chars; }
        Some(std::sync::Arc::new(object))
    }

    /// Append several events atomically.
    pub fn emit_all<I: IntoIterator<Item = GameEvent>>(&mut self, events: I) {
        for event in events { self.emit(event); }
    }

    /// Snapshot the grant's availability and event match, without putting
    /// anything on the stack or running SBAs during an instruction. Unlike
    /// registered abilities, an attachment's grant cannot be recovered from
    /// the host's registry or LKI after the host and Aura have left.
    fn capture_attachment_triggers(&mut self) {
        use crate::layers::ContinuousEffectKind;
        use crate::triggers::CapturedAttachmentTrigger;
        let event_index = self.event_log.len() - 1;
        let event = &self.event_log[event_index];
        let captures: Vec<_> = self.continuous_effects.iter().filter_map(|e| {
            let ContinuousEffectKind::AttachedCreatureGrantsTriggered { ability } = &e.kind
                else { return None; };
            if !e.is_live(self) { return None; }
            let host = self.objects.get(e.source)?.attached_to?;
            let obj = self.objects.get(host)?;
            if !obj.zone.is_battlefield()
                || self.ability_loss_timestamp(host).is_some_and(|lost| lost > e.timestamp)
                || !ability.matches_event(event, host, obj.controller, self)
            {
                return None;
            }
            Some(CapturedAttachmentTrigger {
                event_index, source: host, controller: obj.controller,
                ability: (**ability).clone(),
            })
        }).collect();
        self.captured_attachment_triggers.extend(captures);
    }

    // --- game-over ---------------------------------------------------------

    pub fn is_game_over(&self) -> bool { self.result.is_some() }
}

// =============================================================================
// PlayerState
// =============================================================================

/// Per-player game state. Cloning a `PlayerState` is a deep copy of all
/// fields; `GameState` clones in turn clone each `PlayerState`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerState {
    pub id: PlayerId,
    pub life: i32,
    pub mana_pool: ManaPool,
    /// Completed casts by this player across the entire game, including
    /// spells later countered and casts from other zones. Stack copies do
    /// not count. Updated by `emit_spell_cast`, never reset at a new turn.
    #[serde(default)]
    pub spells_cast_this_game: u32,
    /// Land plays remaining this turn.
    pub land_plays_remaining: u32,
    /// Base land plays per turn (raised by Exploration, Azusa, etc.).
    pub land_plays_per_turn: u32,
    /// Sticky flag for CR 704.5b — loses on next SBA check.
    pub has_drawn_from_empty_library: bool,
    pub poison_counters: u32,
    /// Was this player dealt damage at all this turn? Drives
    /// Bloodthirst (CR 702.54a). Set by `deal_damage`, cleared for
    /// every player at the untap step.
    pub damaged_this_turn: bool,
    pub commander_damage: HashMap<ObjectId, u32>,
    pub has_lost: bool,
    pub has_conceded: bool,
    /// Objects whose identity this player is known to have learned about
    /// (e.g. revealed from hand, scried to top). Drives the `View`
    /// projection used for information-set reasoning.
    pub known_cards: HashSet<ObjectId>,
    /// Energy counters (Kaladesh+ mechanic) — tracked per CR 122.2b.
    pub energy: u32,
    /// Experience counters (Commander mechanic).
    pub experience: u32,
    /// CR 309 — the player's current spot in a dungeon, if they're
    /// venturing (`None` = not in a dungeon). Advanced by
    /// [`crate::effects::Effect::Venture`]; the room data lives in
    /// [`crate::dungeon`].
    pub dungeon: Option<crate::dungeon::DungeonPosition>,
    /// How many dungeons the player has completed this game (CR 309.7).
    #[serde(default)]
    pub dungeons_completed: u32,
    /// Library ordering. `library_top_to_bottom[0]` is the top of the
    /// library (next card drawn); the last element is the bottom.
    /// Maintained by [`GameState::move_object_to_zone`] and the dedicated
    /// draw / put-on-top / put-on-bottom helpers.
    pub library_top_to_bottom: Vec<ObjectId>,
    /// How many mulligans this player has taken this game (CR 103.5). See
    /// [`GameState::counted_mulligans`] for the ones that cost a card.
    pub mulligans_taken: u32,
    /// This player has said they will take a mulligan, and has not finished
    /// it: everyone declares first, and the cards for the bottom of the
    /// library are part of the mulligan (CR 103.5).
    #[serde(default)]
    pub mulligan_declared: bool,
    /// This player has kept, and takes no further mulligans.
    pub mulligan_decided: bool,
}

impl PlayerState {
    pub fn new(id: PlayerId, starting_life: i32) -> Self {
        Self {
            id,
            life: starting_life,
            mana_pool: ManaPool::new(),
            spells_cast_this_game: 0,
            land_plays_remaining: 1,
            land_plays_per_turn: 1,
            has_drawn_from_empty_library: false,
            poison_counters: 0,
            damaged_this_turn: false,
            commander_damage: HashMap::default(),
            has_lost: false,
            has_conceded: false,
            known_cards: HashSet::default(),
            energy: 0,
            experience: 0,
            dungeon: None,
            dungeons_completed: 0,
            library_top_to_bottom: Vec::new(),
            mulligans_taken: 0,
            mulligan_declared: false,
            mulligan_decided: false,
        }
    }

    /// True if this player can still play a land this turn.
    pub fn can_play_land(&self) -> bool {
        !self.has_lost && self.land_plays_remaining > 0
    }

    /// Reset `land_plays_remaining = land_plays_per_turn`. Called at the
    /// start of each turn by the engine.
    pub fn reset_land_plays(&mut self) {
        self.land_plays_remaining = self.land_plays_per_turn;
    }

    /// True if this player has not yet lost the game.
    pub fn is_alive(&self) -> bool { !self.has_lost }
}

// =============================================================================
// Turn / priority helpers — convenience constructors
// =============================================================================
//
// These live here rather than in turn.rs / priority.rs so that state.rs has
// what it needs to build an empty GameState; turn.rs and priority.rs can
// also add richer APIs later.

impl TurnState {
    /// State at the very start of game — turn 1, untap step, given active
    /// player.
    pub fn new_initial(active_player: PlayerId) -> Self {
        Self {
            active_player,
            turn_number: 1,
            phase: crate::turn::Phase::Beginning,
            step: crate::turn::Step::Untap,
            extra_turns: std::collections::VecDeque::new(),
            extra_combats: 0,
        }
    }
}

impl PriorityState {
    /// State at the very start of game — the named player has priority,
    /// zero passes.
    pub fn new(player: PlayerId) -> Self {
        Self {
            player,
            consecutive_passes: 0,
            special_action: None,
        }
    }
}

// =============================================================================
// GameResult
// =============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GameResult {
    Win(PlayerId),
    Draw,
    /// Multiplayer: one player eliminated but the game continues.
    Eliminated(PlayerId),
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::GameEvent;

    // --- construction --------------------------------------------------------

    #[test]
    fn new_creates_requested_player_count() {
        let s = GameState::new(2, 42);
        assert_eq!(s.num_players(), 2);
        assert_eq!(s.players.len(), 2);
    }

    #[test]
    fn new_starts_each_player_at_20_life() {
        let s = GameState::new(4, 0);
        for p in 0..4 {
            assert_eq!(s.player(p).life, DEFAULT_STARTING_LIFE);
        }
    }

    #[test]
    fn new_initial_ids_and_flags() {
        let s = GameState::new(2, 0);
        assert_eq!(s.next_object_id, FIRST_OBJECT_ID);
        assert!(s.event_log.is_empty());
        assert!(s.stack.is_empty());
        assert!(s.objects.is_empty());
        assert!(s.combat.is_none());
        assert!(s.result.is_none());
        assert!(!s.is_game_over());
    }

    #[test]
    fn new_seed_is_preserved() {
        let s = GameState::new(2, 12345);
        assert_eq!(s.rng_seed, 12345);
    }

    #[test]
    #[should_panic(expected = "at least one player")]
    fn new_with_zero_players_panics() {
        let _ = GameState::new(0, 0);
    }

    // --- discard_at_random ---------------------------------------------------

    #[test]
    fn discard_at_random_moves_cards_from_hand_to_graveyard() {
        use crate::objects::{Characteristics, GameObject};
        use crate::types::TypeLine;
        let mut s = GameState::new(2, 7);
        for _ in 0..3 {
            let id = s.allocate_object_id();
            let chars = Characteristics {
                types: TypeLine::CREATURE.into(),
                ..Default::default()
            };
            s.objects.insert(GameObject::new(id, 0, Zone::Hand(0), 1, chars));
        }
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 3);

        // Discards exactly N, moving them hand→graveyard.
        let discarded = s.discard_at_random(0, 2);
        assert_eq!(discarded.len(), 2);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1);
        assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 2);

        // Asking for more than remain discards only what's there (no panic).
        let rest = s.discard_at_random(0, 5);
        assert_eq!(rest.len(), 1);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0);
        assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 3);
    }

    // --- player access -------------------------------------------------------

    #[test]
    fn player_mut_allows_mutation() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).life = 15;
        assert_eq!(s.player(0).life, 15);
        assert_eq!(s.player(1).life, DEFAULT_STARTING_LIFE);
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn player_out_of_range_panics() {
        let s = GameState::new(2, 0);
        let _ = s.player(5);
    }

    // --- active / priority / opponents --------------------------------------

    #[test]
    fn active_and_priority_player_default_to_zero() {
        let s = GameState::new(2, 0);
        assert_eq!(s.active_player(), 0);
        assert_eq!(s.priority_player(), 0);
    }

    #[test]
    fn opponents_of_excludes_self() {
        let s = GameState::new(4, 0);
        let opps: Vec<_> = s.opponents_of(1).collect();
        assert_eq!(opps, vec![0, 2, 3]);
    }

    #[test]
    fn sole_opponent_in_two_player_game() {
        let s = GameState::new(2, 0);
        assert_eq!(s.sole_opponent(0), 1);
        assert_eq!(s.sole_opponent(1), 0);
    }

    #[test]
    #[should_panic(expected = "only valid for 2-player")]
    fn sole_opponent_panics_outside_two_player() {
        let s = GameState::new(4, 0);
        let _ = s.sole_opponent(0);
    }

    // --- allocate_object_id --------------------------------------------------

    #[test]
    fn allocate_object_id_is_monotonic_and_unique() {
        let mut s = GameState::new(2, 0);
        let a = s.allocate_object_id();
        let b = s.allocate_object_id();
        let c = s.allocate_object_id();
        assert_eq!(a, FIRST_OBJECT_ID);
        assert_eq!(b, a + 1);
        assert_eq!(c, b + 1);
        assert_eq!(s.next_object_id, c + 1);
    }

    // --- emit ---------------------------------------------------------------

    #[test]
    fn emit_appends_events_in_order() {
        let mut s = GameState::new(2, 0);
        s.emit(GameEvent::TurnBegins { player: 0, turn_number: 1 });
        s.emit(GameEvent::TurnEnds { player: 0 });
        assert_eq!(s.event_log.len(), 2);
        assert!(matches!(s.event_log[0], GameEvent::TurnBegins { .. }));
        assert!(matches!(s.event_log[1], GameEvent::TurnEnds { .. }));
    }

    #[test]
    fn emit_all_extends_log() {
        let mut s = GameState::new(2, 0);
        s.emit_all([
            GameEvent::TurnBegins { player: 0, turn_number: 1 },
            GameEvent::PhaseBegins { phase: crate::turn::Phase::PreCombatMain },
        ]);
        assert_eq!(s.event_log.len(), 2);
    }

    // --- zone queries --------------------------------------------------------

    #[test]
    fn zone_queries_delegate_to_arena() {
        use crate::objects::{GameObject, Characteristics};
        use crate::types::{TypeLine, PtValue};

        let mut s = GameState::new(2, 0);
        let creature_char = Characteristics {
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        };
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, creature_char));

        assert_eq!(s.zone_count(Zone::Battlefield), 1);
        assert_eq!(s.zone_count(Zone::Hand(0)), 0);
        assert_eq!(s.objects_in_zone(Zone::Battlefield).count(), 1);
    }

    // --- clone independence --------------------------------------------------

    #[test]
    fn clone_of_state_is_independent() {
        let mut a = GameState::new(2, 0);
        let mut b = a.clone();

        // Mutate clone.
        b.player_mut(0).life = 1;
        b.emit(GameEvent::TurnEnds { player: 0 });
        let _ = b.allocate_object_id();

        // Original is untouched.
        assert_eq!(a.player(0).life, DEFAULT_STARTING_LIFE);
        assert!(a.event_log.is_empty());
        assert_eq!(a.next_object_id, FIRST_OBJECT_ID);

        // Clone has the mutations.
        assert_eq!(b.player(0).life, 1);
        assert_eq!(b.event_log.len(), 1);
        assert_eq!(b.next_object_id, FIRST_OBJECT_ID + 1);

        // Original modification doesn't leak to the clone either.
        a.player_mut(1).life = 5;
        assert_eq!(b.player(1).life, DEFAULT_STARTING_LIFE);
    }

    // --- game over -----------------------------------------------------------

    #[test]
    fn is_game_over_reflects_result() {
        let mut s = GameState::new(2, 0);
        assert!(!s.is_game_over());
        s.result = Some(GameResult::Win(0));
        assert!(s.is_game_over());
    }

    // --- PlayerState helpers -------------------------------------------------

    #[test]
    fn can_play_land_starts_true() {
        let p = PlayerState::new(0, 20);
        assert!(p.can_play_land());
        assert_eq!(p.land_plays_remaining, 1);
    }

    #[test]
    fn can_play_land_is_false_after_lost() {
        let mut p = PlayerState::new(0, 20);
        p.has_lost = true;
        assert!(!p.can_play_land());
    }

    #[test]
    fn reset_land_plays_to_per_turn() {
        let mut p = PlayerState::new(0, 20);
        p.land_plays_per_turn = 2;
        p.land_plays_remaining = 0;
        p.reset_land_plays();
        assert_eq!(p.land_plays_remaining, 2);
    }

    #[test]
    fn is_alive_tracks_has_lost() {
        let mut p = PlayerState::new(0, 20);
        assert!(p.is_alive());
        p.has_lost = true;
        assert!(!p.is_alive());
    }

    #[test]
    fn life_totals_reads_in_player_order() {
        let mut s = GameState::new(3, 0);
        s.player_mut(0).life = 18;
        s.player_mut(1).life = 7;
        s.player_mut(2).life = 30;
        assert_eq!(s.life_totals(), vec![18, 7, 30]);
    }

    // --- spec-match new_game / new_game_with_format ------------------------

    fn register_stub_land(
        registry: &mut crate::registry::CardRegistry,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern("Mountain");
        let chars = crate::objects::Characteristics {
            name,
            types: crate::types::TypeLine::LAND.into(),
            ..Default::default()
        };
        registry.register(
            crate::registry::CardDefinition::new(name, chars))
    }

    #[test]
    fn new_game_associated_fn_matches_engine_new_game() {
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_stub_land(&mut registry);
        let deck = vec![card; 60];
        let from_state = GameState::new_game(
            vec![deck.clone(), deck.clone()], &registry, 7);
        let (from_engine, _) = crate::engine::new_game(
            vec![deck.clone(), deck], &registry, 7);
        assert_eq!(from_state.format, from_engine.format);
        assert_eq!(from_state.player(0).life, from_engine.player(0).life);
        assert_eq!(
            from_state.objects.count_in_zone(crate::zones::Zone::Hand(0)),
            from_engine.objects.count_in_zone(crate::zones::Zone::Hand(0)),
        );
    }

    #[test]
    fn new_game_with_format_associated_fn_uses_custom_format() {
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_stub_land(&mut registry);
        let deck = vec![card; 100];
        let s = GameState::new_game_with_format(
            vec![deck.clone(), deck],
            crate::format::FormatConfig::commander(),
            &registry, 42,
        );
        assert_eq!(s.player(0).life, 40);
        assert!(s.format.use_command_zone);
    }

    // --- MDFC CR 712.2b revert for back-face SPELL paths -------------------
    //
    // The default_face_characteristics + swap_to_zone_reid revert loop is
    // exercised today by the land back-face tests in
    // seed_integration.rs. apply_cast_spell's MdfcBack branch also
    // populates the snapshot for SPELL back faces, but no registered
    // card has a spell back face, so those paths sit untested. These
    // state-level tests simulate the cast-time swap + snapshot and
    // verify the revert fires correctly when the object leaves either
    // the stack (counter, fizzle) or the battlefield (death, bounce).

    /// Build (front, back) characteristics pairs for a synthetic
    /// MDFC whose back face is a 2/2 creature. Front is a 1/1
    /// creature; both are vanilla.
    fn synthetic_mdfc_chars(
        interner: &mut crate::types::StringInterner,
    ) -> (crate::objects::Characteristics, crate::objects::Characteristics) {
        use crate::objects::Characteristics;
        use crate::types::{TypeLine, PtValue};
        let front_name = interner.intern("MDFC Front");
        let back_name = interner.intern("MDFC Back");
        let front = Characteristics {
            name: front_name,
            mana_cost: Some(crate::mana::ManaCost::parse("{G}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        let back = Characteristics {
            name: back_name,
            mana_cost: Some(crate::mana::ManaCost::parse("{1}{G}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        };
        (front, back)
    }

    /// Simulate `apply_cast_spell`'s MdfcBack swap on an object
    /// sitting in `zone`: swap chars to back, stash front on
    /// `default_face_characteristics`, set `visible_face = 1`.
    fn install_mdfc_back_cast_state(
        s: &mut GameState, id: ObjectId,
        front: crate::objects::Characteristics,
        back: crate::objects::Characteristics,
    ) {
        let obj = s.objects.get_mut(id).expect("object in arena");
        obj.characteristics = back;
        obj.default_face_characteristics = Some(front);
        obj.visible_face = 1;
    }

    #[test]
    fn mdfc_back_face_creature_dies_and_reverts_in_graveyard() {
        // CR 712.2b — a back-face creature that resolves to the
        // battlefield sits as the 2/2 back face. On death the
        // graveyard object reverts to the 1/1 front face.
        use crate::objects::GameObject;
        let mut interner = crate::types::StringInterner::new();
        let (front, back) = synthetic_mdfc_chars(&mut interner);
        let mut s = GameState::new(2, 0);
        let obj_id = s.allocate_object_id();
        // Place on battlefield with the back-face state apply_cast_spell
        // would have installed at cast time and finalize_resolved_spell
        // would have carried through the stack→battlefield swap.
        s.objects.insert(GameObject::new(
            obj_id, 0, crate::zones::Zone::Battlefield, 1, back.clone()));
        install_mdfc_back_cast_state(&mut s, obj_id, front.clone(), back.clone());
        assert!(s.objects.get(obj_id).unwrap().is_creature());
        assert_eq!(s.objects.get(obj_id).unwrap().characteristics.name,
            back.name);
        assert_eq!(s.objects.get(obj_id).unwrap().visible_face, 1);

        // Die — move to graveyard.
        let new_id = s.move_object_to_zone(
            obj_id, crate::zones::Zone::Graveyard(0),
            crate::events::MoveCause::StateBasedAction).unwrap();

        let grave = s.objects.get(new_id).expect("graveyard object");
        assert_eq!(grave.characteristics.name, front.name,
            "graveyard shows front-face name per CR 712.2b");
        assert_eq!(grave.visible_face, 0,
            "visible_face reset on revert");
        assert!(grave.default_face_characteristics.is_none(),
            "snapshot cleared after revert");
        // P/T reflects front-face values.
        assert_eq!(grave.characteristics.power,
            Some(crate::types::PtValue::Fixed(1)));
        assert_eq!(grave.characteristics.toughness,
            Some(crate::types::PtValue::Fixed(1)));
    }

    #[test]
    fn mdfc_back_face_spell_countered_on_stack_reverts_in_graveyard() {
        // CR 712.2b — a back-face spell countered on the stack lands
        // in the graveyard as its front face. Exercises the
        // stack→graveyard leg of swap_to_zone_reid's revert (the
        // land-play tests only cover the battlefield→graveyard leg).
        use crate::objects::GameObject;
        use crate::stack::{StackEntry, ModeChoice};
        use crate::targets::TargetSelection;
        let mut interner = crate::types::StringInterner::new();
        let (front, back) = synthetic_mdfc_chars(&mut interner);
        let mut s = GameState::new(2, 0);
        let card_in_hand = s.allocate_object_id();
        // Start in hand as front-face (the natural resting state).
        s.objects.insert(GameObject::new(
            card_in_hand, 0, crate::zones::Zone::Hand(0), 1, front.clone()));
        // Simulate the MdfcBack swap apply_cast_spell would do before
        // handing off to announce_spell_on_stack.
        install_mdfc_back_cast_state(
            &mut s, card_in_hand, front.clone(), back.clone());
        let stack_id = s.announce_spell_on_stack(
            card_in_hand, 0, TargetSelection::new(), Vec::<ModeChoice>::new(),
            None, Vec::new());
        assert_eq!(s.objects.get(stack_id).unwrap().characteristics.name,
            back.name, "stack entry carries back-face chars");
        assert_eq!(s.objects.get(stack_id).unwrap().visible_face, 1);

        // Counter — pops the stack entry and routes to graveyard via
        // swap_to_zone_reid, which runs the CR 712.2b revert.
        let entry = s.remove_stack_entry_by_id(stack_id)
            .expect("stack entry present");
        assert!(matches!(entry,
            StackEntry { .. }));
        s.counter_resolved_spell(entry);

        // Find the graveyard object (re-id again on the counter move).
        let grave = s.objects.iter()
            .find(|o| matches!(o.zone, crate::zones::Zone::Graveyard(_))
                && o.characteristics.name == front.name)
            .expect("countered spell in graveyard");
        assert_eq!(grave.visible_face, 0,
            "visible_face reset on counter-driven revert");
        assert!(grave.default_face_characteristics.is_none(),
            "snapshot cleared on counter-driven revert");
    }

    #[test]
    fn front_face_cast_never_snapshots_and_revert_is_a_noop() {
        // Negative control — a front-face cast doesn't populate
        // default_face_characteristics, so the generic revert in
        // swap_to_zone_reid is a no-op. Guards against a regression
        // where an unrelated zone-change path wrongly initializes the
        // snapshot.
        use crate::objects::GameObject;
        let mut interner = crate::types::StringInterner::new();
        let (front, _back) = synthetic_mdfc_chars(&mut interner);
        let mut s = GameState::new(2, 0);
        let obj_id = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            obj_id, 0, crate::zones::Zone::Battlefield, 1, front.clone()));
        assert!(s.objects.get(obj_id).unwrap()
            .default_face_characteristics.is_none());

        let new_id = s.move_object_to_zone(
            obj_id, crate::zones::Zone::Graveyard(0),
            crate::events::MoveCause::StateBasedAction).unwrap();

        let grave = s.objects.get(new_id).unwrap();
        assert_eq!(grave.characteristics.name, front.name);
        assert_eq!(grave.visible_face, 0);
        assert!(grave.default_face_characteristics.is_none(),
            "no snapshot ever installed on a front-face cast");
    }

    // --- printed abilities (A1.5iw) ------------------------------------------

    /// What a delayed ability is an ability of is remembered while that
    /// ability waits, and no longer (CR 603.7d, 603.7e): a permanent that
    /// left, a spell that resolved. Nothing else outlives the release.
    #[test]
    fn the_source_of_a_waiting_delayed_ability_is_remembered() {
        use crate::objects::{Characteristics, GameObject};
        use crate::triggers::{DelayedTrigger, PendingTrigger, TriggerCondition};
        fn nothing(_: &GameState, _: &PendingTrigger, _: &crate::registry::CardRegistry) -> Vec<crate::effects::Effect> {
            Vec::new()
        }
        let mut s = GameState::new(2, 0);
        let [maker, other] = [(); 2].map(|_| {
            let id = s.allocate_object_id();
            let types = crate::types::TypeLine::CREATURE.into();
            s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, Characteristics { types, ..Default::default() }));
            id
        });
        s.register_delayed_trigger(DelayedTrigger::one_shot(maker, 0, TriggerCondition::StepBegins {
            step: crate::turn::Step::End, whose: crate::targets::ControllerConstraint::Any }, nothing));
        for id in [maker, other] {
            s.move_object_to_zone(id, Zone::Graveyard(0), crate::events::MoveCause::StateBasedAction).unwrap();
        }
        s.retire_lki();
        s.release_held_lki();
        assert!(s.lki(maker).is_some(), "its delayed ability is still to come");
        assert!(s.lki(other).is_none(), "nothing reads this one");
        assert!(s.objects.get(maker).is_none(), "and it names no object");
        s.delayed_triggers.clear();
        s.release_held_lki();
        assert!(s.lki(maker).is_none(), "forgotten once the ability is gone");
    }

    /// The list's flag is up while something may have lost its printed
    /// abilities: while an effect can take them, and while a permanent is
    /// remembered that left without them.
    #[test]
    fn the_flag_for_printed_abilities_goes_down_again() {
        use crate::layers::{ContinuousEffect, Duration};
        use crate::objects::{Characteristics, GameObject};
        let mut s = GameState::new(2, 0);
        let [one, two] = [(); 2].map(|_| {
            let id = s.allocate_object_id();
            let types = crate::types::TypeLine::LAND.into();
            s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, Characteristics { types, ..Default::default() }));
            id
        });
        assert!(!s.may_take_printed_abilities() && s.has_printed_abilities(one));
        s.add_continuous_effect(ContinuousEffect::set_land_types(one, one, Default::default(), Duration::WhileSourceOnBattlefield));
        assert!(s.may_take_printed_abilities() && !s.has_printed_abilities(one) && s.has_printed_abilities(two));

        let new_id = s.move_object_to_zone(one, Zone::Graveyard(0), crate::events::MoveCause::StateBasedAction).unwrap();
        assert!(s.continuous_effects.is_empty(), "the effect has gone with it");
        assert!(s.may_take_printed_abilities() && !s.has_printed_abilities(one));
        assert!(s.has_printed_abilities(new_id) && s.has_printed_abilities(two), "the card in the graveyard has its own");

        s.retire_lki();
        assert!(!s.has_printed_abilities(one), "still remembered");
        s.release_held_lki();
        assert!(!s.may_take_printed_abilities(), "forgotten");
    }

    // --- staged departures (A1.5bp) ------------------------------------------

    #[test]
    fn staging_holds_only_several_permanents_and_never_one_twice() {
        use crate::objects::{Characteristics, GameObject};
        use crate::types::{PtValue, TypeLine};
        let mut s = GameState::new(2, 0);
        let put = |s: &mut GameState, zone: Zone| {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(id, 0, zone, 1, Characteristics {
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(2)),
                toughness: Some(PtValue::Fixed(2)),
                ..Default::default()
            }));
            id
        };
        let (a, b, c) = (
            put(&mut s, Zone::Battlefield),
            put(&mut s, Zone::Battlefield),
            put(&mut s, Zone::Battlefield),
        );
        let in_hand = put(&mut s, Zone::Hand(0));

        // One departure is captured as it leaves; nothing is computed ahead.
        assert!(s.stage_departures(&[a]).is_empty());
        assert!(s.staged_departures.is_empty());

        // A card that is not on the battlefield has no departure to stage.
        assert_eq!(s.stage_departures(&[a, in_hand, b]), vec![a, b]);
        assert!(!s.staged_departures.contains_key(&in_hand));

        // A wider batch around a narrower one stages only what is new, so
        // handing its own list back leaves the narrower batch's captures.
        let outer = s.stage_departures(&[b, c]);
        assert_eq!(outer, vec![c]);
        s.unstage_departures(&outer);
        assert!(s.staged_departures.contains_key(&a) && s.staged_departures.contains_key(&b));
        assert!(!s.staged_departures.contains_key(&c));
        s.unstage_departures(&[a, b]);
        assert!(s.staged_departures.is_empty());
    }
}
