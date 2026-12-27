// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Game-driving core for the `arcana-web` server, kept separate from the HTTP
//! wiring (`main.rs`) so it can be unit-tested without a socket.
//!
//! [`GameCore`] owns one interactive [`Session`] (human seat P0 vs a snappy bot
//! seat P1) and exposes exactly what the two play endpoints need:
//!
//! * [`GameCore::snapshot`] — drive the session through every bot/trivial
//!   decision (`Session::advance`) and project the resulting human decision (or
//!   the finished game) into a serializable [`StateResponse`]. Backs `GET /state`.
//! * [`GameCore::apply_index`] — apply the human's chosen action by its index
//!   into the most-recently-surfaced legal list, then snapshot again. Backs
//!   `POST /action`. Out-of-range indices and "no decision pending" are returned
//!   as a graceful [`ApplyError`], never a panic.
//!
//! The wire format is [`arcana_core::view::ViewState`] (plus the opponent action
//! log), which serde-serializes to JSON and is what the browser renders.

use std::fmt;
use std::sync::Arc;

pub mod assets;
pub mod deckstore;
pub mod matchmaking;
pub mod savedgame;
pub mod review;
pub mod library;
pub mod deckrecord;
pub mod cardsearch;
mod moves;
#[cfg(test)]
mod theme_contrast;
#[cfg(test)]
mod components_check;

use arcana_ai::information_set::{project, DeckList};
use arcana_ai::search::{MaterialValue, Playstyle, ValueMcPolicy};
use arcana_ai::session::{Seat, Session, Turn};
use arcana_core::actions::Action;
use arcana_core::catalog::{card_info, CardInfo};
use arcana_core::deck::parse_deck_text;
use arcana_core::combat::{
    attacker_options, blocker_options, damage_targets, lethal_assignment,
    AttackerDeclaration, BlockerDeclaration, DamageAssignment,
    DefendingEntity,
};
use arcana_core::effects::KeywordAbility;
use arcana_core::legal_actions::Illegal;
use arcana_core::objects::ObjectId;
use arcana_core::record::Catchup;
use arcana_core::state::GameState;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameResult;
use arcana_core::types::{CardId, ColorSet, PlayerId};
use arcana_core::view::{
    action_source, action_targets, build_choice_view, looked_at, object_view, view_state, ActionView, CardView, TargetRef,
    ViewState,
};
use serde::{Deserialize, Serialize};

use savedgame::{GameStore, Marks, SavedSeat, StackLook};

/// The human always sits in seat 0; the bot in seat 1.
pub const HUMAN: PlayerId = 0;
/// Deck seed for the (mirrored) sample decks — fixed so both seats are even.
pub const DECK_SEED: u64 = 7;

/// A resolved deck entry for the deckbuilder: the full card info plus its count.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DeckEntry {
    pub info: CardInfo,
    pub count: u32,
}

/// The result of importing a deck list: resolved main + sideboard (renderable
/// cards) and the names that didn't resolve against the catalog.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ImportedDeck {
    pub name: String,
    pub main: Vec<DeckEntry>,
    pub sideboard: Vec<DeckEntry>,
    /// Every name the catalog lacks, with its copies in the whole list.
    pub unresolved: Vec<(String, u32)>,
    /// Those that stood in the sideboard, with their copies there; the rest
    /// leave the maindeck short.
    pub unresolved_sideboard: Vec<(String, u32)>,
    /// The lines of the list that could not be read, as written.
    pub skipped: Vec<String>,
}

/// Parse an Arena/MTGO deck list and project each resolved id to a [`CardInfo`]
/// so the deckbuilder can render it directly.
pub fn resolve_import(reg: &CardRegistry, text: &str) -> ImportedDeck {
    let p = parse_deck_text(text, reg);
    let proj = |entries: &[(arcana_core::types::CardId, u32)]| -> Vec<DeckEntry> {
        entries.iter()
            .filter_map(|(id, count)| card_info(reg, *id).map(|info| DeckEntry { info, count: *count }))
            .collect()
    };
    ImportedDeck {
        name: p.name,
        main: proj(&p.main),
        sideboard: proj(&p.sideboard),
        unresolved: p.unresolved,
        unresolved_sideboard: p.unresolved_sideboard,
        skipped: p.skipped,
    }
}

/// One opponent action worth showing the human ("Opponent: cast …").
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RecentAction {
    pub player: PlayerId,
    pub description: String,
}

/// Which kind of combat decision the human is being asked for.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CombatKind {
    Attackers,
    Blockers,
    /// Distribute each attacker's combat damage across its blockers.
    AssignDamage,
}

/// An attacker that must distribute its combat damage. `power` is the total to
/// assign among `targets`, its blockers, in any division; `trample` allows the
/// sum to be less than `power` (the remainder tramples over to the defending
/// player) once each target has its `lethal` amount. `auto` is the engine's
/// suggestion, the division that kills the most. `lethal` and `auto` run
/// parallel to `targets`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DamageGroup {
    pub attacker: ObjectId,
    pub power: u32,
    pub trample: bool,
    pub targets: Vec<ObjectId>,
    pub lethal: Vec<u32>,
    pub auto: Vec<u32>,
}

/// One of the human's creatures that may attack, plus the entities it could
/// attack (usually just the lone opponent; a planeswalker/battle adds options).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AttackerOption {
    pub id: ObjectId,
    pub defenders: Vec<DefendingEntity>,
}

/// One of the human's creatures that may block, plus the attackers it can be
/// declared against.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BlockerOption {
    pub id: ObjectId,
    pub can_block: Vec<ObjectId>,
}

/// A pending combat declaration, expressed as per-creature option sets so the
/// frontend can build the declaration one click at a time (instead of choosing
/// from the engine's full enumeration of whole declarations, which is
/// combinatorial). Derived from the cached legal list via the
/// [`arcana_core::combat`] helpers, so no combat rules are duplicated client-side.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CombatPrompt {
    pub kind: CombatKind,
    /// Populated when `kind == Attackers`.
    pub attackers: Vec<AttackerOption>,
    /// Populated when `kind == Blockers`.
    pub blockers: Vec<BlockerOption>,
    /// The attacking creatures the human is defending against (for display /
    /// highlight). Populated when `kind == Blockers`.
    pub incoming: Vec<ObjectId>,
    /// Populated when `kind == AssignDamage`.
    pub damage: Vec<DamageGroup>,
}

/// The human's incremental combat declaration, sent back to `/combat`. The
/// engine checks it against the rules; an empty set means "declare no
/// attackers / no blockers".
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CombatSubmission {
    Attackers { attackers: Vec<AttackerDeclaration> },
    Blockers { blockers: Vec<BlockerDeclaration> },
    /// Per attacker: its (blocker, amount) distribution.
    Damage { distributions: Vec<DamageAssignment> },
}

impl From<CombatSubmission> for Action {
    fn from(sub: CombatSubmission) -> Action {
        match sub {
            CombatSubmission::Attackers { mut attackers } => {
                // In id order, as the engine lists them, not in click order.
                attackers.sort_by_key(|d| d.attacker);
                Action::DeclareAttackers { attackers }
            }
            CombatSubmission::Blockers { blockers } => Action::DeclareBlockers { blockers },
            CombatSubmission::Damage { distributions } => Action::AssignCombatDamage { distributions },
        }
    }
}

/// The JSON payload `/state`, `/action`, and `/combat` return: the human's view
/// of the game, whatever the opponent did since the human last acted, and — when
/// the pending decision is a combat declaration — the per-creature option sets
/// for the rich combat builder.
/// A heuristic evaluation of the position from the human's seat — for the
/// eval it sends with each state (the play screen no longer draws it). `value` is the material heuristic (~[-1, 1], terminal ±1);
/// `win_pct` is the logistic map of it to 0..100, with the scale CALIBRATED
/// against self-play outcomes (`arcana_ai::calibrate`), so it's a checked
/// estimate (referee-relative, not perfect-play truth) rather than an arbitrary
/// constant.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Eval {
    pub value: f32,
    pub win_pct: f32,
}

/// Composition of the human's own library, for the draw-odds panel. (The player
/// legitimately knows their decklist, so what's LEFT in the library is derivable;
/// the opponent's library is never exposed.) The client computes hypergeometric
/// draw odds from these counts.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LibraryStats {
    pub total: usize,
    pub by_type: Vec<(String, usize)>,
    pub by_cmc: Vec<(u32, usize)>,
    pub by_name: Vec<(String, usize)>,
}

fn eval_for(state: &GameState, seat: PlayerId) -> Eval {
    let value = arcana_ai::search::value(state, seat);
    let win_pct = 100.0 * arcana_ai::calibrate::win_probability(value);
    Eval { value, win_pct }
}

/// `seat`'s per-permanent card power (marginal win% in this position), sorted
/// descending. Cheap (no clones/rollouts); see `card_marginal_values`.
fn card_power_for(state: &GameState, seat: PlayerId) -> Vec<CardPower> {
    arcana_ai::search::card_marginal_values(state, seat)
        .into_iter()
        .map(|(id, win_pct)| CardPower { id, win_pct })
        .collect()
}

fn library_stats(state: &GameState, reg: &CardRegistry, seat: PlayerId) -> LibraryStats {
    use std::collections::HashMap;
    let mut by_type: HashMap<&'static str, usize> = HashMap::new();
    let mut by_cmc: HashMap<u32, usize> = HashMap::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut total = 0;
    for o in state.objects.objects_in_zone(arcana_core::zones::Zone::Library(seat)) {
        total += 1;
        let c = &o.characteristics;
        let t = &c.types;
        for (label, present) in [
            ("Creature", t.is_creature()), ("Land", t.is_land()),
            ("Instant", t.is_instant()), ("Sorcery", t.is_sorcery()),
            ("Artifact", t.is_artifact()), ("Enchantment", t.is_enchantment()),
            ("Planeswalker", t.is_planeswalker()), ("Battle", t.is_battle()),
        ] {
            if present { *by_type.entry(label).or_insert(0) += 1; }
        }
        *by_cmc.entry(c.mana_value().min(20)).or_insert(0) += 1;
        let name = reg.interner().resolve(c.name).unwrap_or_default().to_string();
        *by_name.entry(name).or_insert(0) += 1;
    }
    let mut by_type: Vec<(String, usize)> = by_type.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    by_type.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut by_cmc: Vec<(u32, usize)> = by_cmc.into_iter().collect();
    by_cmc.sort_by_key(|(c, _)| *c);
    let mut by_name: Vec<(String, usize)> = by_name.into_iter().collect();
    by_name.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    LibraryStats { total, by_type, by_cmc, by_name }
}

/// One ranked line for coach mode: the human
/// action `index` (the same index `/action` consumes), its readable `label`, the
/// mean value-MC rollout `value` (~[-1, 1] from the human's seat) and its
/// calibrated `win_pct`. Sorted by value descending. The search is the bot's,
/// on sampled worlds (`arcana_ai::search::ValueMcPolicy::rank_actions`), at
/// the panel's own budget and seed, so its lines are the bot's candidates: a
/// line can be a play (A1.5ci), the mana abilities that make a cast legal and
/// the cast, labeled by the cast. A play's `index` is past the end of the
/// legal list; it carries its `plan`, which `/play` applies
/// ([`GameCore::apply_plan`]). Every other line has no plan.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Suggestion {
    pub index: usize,
    pub label: String,
    pub value: f32,
    pub win_pct: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Vec<Action>>,
    /// What the line acts from and at, as [`arcana_core::view::ActionView`]
    /// says it of a legal action: the table writes the chance on that card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetRef>,
    /// The creatures an attack or a block sends, each with the attacker it
    /// blocks. `None` for every other line; empty declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sends: Option<Vec<(ObjectId, Option<ObjectId>)>>,
}

/// What the table shows beyond the cards of the [`ViewState`]: what is true of
/// each permanent now, and the stack with its controllers and targets.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Table {
    /// Only the permanents with something to say (tapped is in the view).
    pub marks: Vec<(ObjectId, Marks)>,
    /// Top first; an ability is here as well as a spell.
    pub stack: Vec<StackItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StackItem {
    /// What another spell's target names.
    pub id: ObjectId,
    #[serde(flatten)]
    pub look: StackLook,
    /// The spell, or the card whose ability this is.
    pub card: CardView,
    /// The same targets as [`StackLook::targets`], for marking them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aims: Vec<TargetRef>,
}

/// The [`Table`] of a state already projected to its viewer.
fn table_for(state: &GameState, reg: &CardRegistry) -> Table {
    let plain = Marks::default();
    let marks = state.objects.objects_in_zone(arcana_core::zones::Zone::Battlefield)
        .map(|o| (o.id, savedgame::marks(state, reg, o)))
        .filter(|(_, m)| Marks { tapped: false, ..m.clone() } != plain)
        .collect();
    let stack = savedgame::stack_looks(state, reg).into_iter().zip(state.stack.iter().rev())
        .map(|(look, e)| StackItem {
            id: e.id, look,
            card: object_view(state, reg, e.source),
            aims: e.targets.targets.iter()
                .map(|t| TargetRef { object: t.object_id(), player: t.player_id() }).collect(),
        })
        .collect();
    Table { marks, stack }
}

/// Fixed RNG seed for [`GameCore::suggest`], so re-querying the SAME position
/// returns the SAME ranking (a stable analyst panel); different positions differ
/// naturally because the rolled-out state differs.
const SUGGEST_SEED: u64 = 0x5066_E57E_D11E_5;

/// One permanent's in-game "card power": the object `id`
/// (the frontend resolves its name/art from the view) and `win_pct`, the
/// percentage points of win probability it is worth in the current position
/// (`arcana_ai::search::card_marginal_values`). Sorted descending.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CardPower {
    pub id: ObjectId,
    pub win_pct: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StateResponse {
    pub view: ViewState,
    /// What the bot did during the latest advance. Empty in a networked match,
    /// where the other player's moves are lines of [`Self::events`].
    pub recent: Vec<RecentAction>,
    /// Heuristic position eval from the human's seat.
    pub eval: Eval,
    /// The human's library composition, for what is left and the odds of the next draw.
    pub library: LibraryStats,
    /// `Some` only when the human faces a combat decision.
    pub combat: Option<CombatPrompt>,
    /// `Some(n)` when the human must put `n` cards on the bottom of their
    /// library after a London mulligan (they choose which `n` to bottom; the
    /// rest is their opening hand).
    pub bottom: Option<usize>,
    /// Per-permanent in-game card power for the human's board,
    /// sorted by win% contribution descending.
    pub card_power: Vec<CardPower>,
    /// Notable resolved game events since this seat last saw the state, as
    /// ready-to-log lines from its perspective ("You gain 3 life", "Bolt deals 3
    /// to Grizzly Bears", "Grizzly Bears dies") — enriches the play log with
    /// effect outcomes, not just actions.
    pub events: Vec<String>,
    /// Once a solo game is over, what became of it ([`GameCore::keep_in`]).
    /// Absent before that, in a networked match, and on a server that keeps no
    /// games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<SaveNote>,
    /// Combat, counters, damage and the stack in full.
    #[serde(default)]
    pub table: Table,
    /// The cards this seat is looking at to answer the question: a scry's, or
    /// those on top of a library to pick from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub looking: Vec<CardView>,
    /// What each seat is called, in a solo game. A networked client has the
    /// names from the lobby.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    /// This seat's stops in [`arcana_ai::session::Stops::code`]'s form, for
    /// the strip of steps.
    #[serde(default)]
    pub stops: String,
    /// The window is this seat's only to show an opponent's spell or ability:
    /// there is nothing to respond with ([`Session::shown_only`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shown: bool,
    /// It is this seat's turn and it has a creature able to attack now, so
    /// passing from the first main phase goes to its attack.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_attack: bool,
    /// The ways to cast a card or use an ability that the player asked for
    /// with `/autotap` or `/activate`, when something is left to choose (a
    /// target, even the only one; a mode; an X). Nothing is tapped yet: each
    /// way carries its whole plan, its taps then itself, for `/play`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<Way>,
    /// What could be tapped or exiled to help pay for the card asked for with
    /// `/autotap` (convoke, improvise, delve): permanents of this seat, or
    /// cards in its graveyard. It names those it wants with `with`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub helpers: Vec<ObjectId>,
    /// Cards that became public since this seat last looked, and the
    /// opponent's spells and abilities that went on the stack and are gone from it, for
    /// the table to show a moment ([`Seen`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<Seen>,
}

/// Something the table shows for a moment: a card that became public (milled,
/// discarded, exiled from a library or hand, put onto the battlefield from a
/// library, returned from a graveyard to a hand, or revealed), or an
/// opponent's spell or ability that went on the stack and has left it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Seen {
    /// Whose card or ability it is.
    pub by: PlayerId,
    /// `mill`, `discard`, `exile` (from a library), `exile_hand`,
    /// `battlefield`, `hand`, `reveal`,
    /// `cast`, `ability` or `trigger`.
    pub how: String,
    pub card: CardView,
    /// An ability's text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// One way to cast a card or use an ability, as the legal list would show it
/// once its mana is made, and the plan that makes the mana and does it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Way {
    #[serde(flatten)]
    pub view: ActionView,
    /// The X this way chooses, when its cost has one. A way with an X is
    /// never taken unasked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<u32>,
    /// The permanents the plan taps for mana before the play: what the table
    /// marks while this way is the one being chosen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taps: Vec<ObjectId>,
    /// What this way taps or exiles to help pay ([`StateResponse::helpers`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<ObjectId>,
    pub plan: Vec<Action>,
}

/// The X a cast or an activation chooses for an `{X}` in its cost.
fn chosen_x(a: &Action) -> Option<u32> {
    match a {
        Action::CastSpell { x_value, .. } => *x_value,
        Action::ActivateAbility { additional_costs, .. } => additional_costs.iter().find_map(|c| match c {
            arcana_core::actions::AdditionalCostPayment::ActivationX(x) => Some(*x),
            _ => None,
        }),
        _ => None,
    }
}

/// What a cast taps or exiles to help pay for it.
fn helped_by(a: &Action) -> Vec<ObjectId> {
    let Action::CastSpell { cost_reductions: r, .. } = a else { return Vec::new() };
    r.convoke_taps.iter().flatten().map(|t| t.creature)
        .chain(r.improvise_taps.iter().flatten().copied())
        .chain(r.delve_exiles.iter().flatten().copied()).collect()
}

/// How a player wants a card they cast paid for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PayWish {
    /// Permanents to leave untapped.
    pub keep: Vec<ObjectId>,
    /// Exactly what to tap or exile to help pay, whether or not the legal
    /// list has that set; the rest is paid with mana. `None` leaves it to
    /// the list.
    pub with: Option<Vec<ObjectId>>,
}

/// Whether a finished game was saved.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SaveNote {
    /// Saved under this id.
    Id(String),
    /// Not saved, and why.
    Error(String),
}

/// The number of cards a London-mulligan bottoming asks for, or `None` if no
/// bottoming is pending (derived from the canonical [`Action::BottomCards`]).
fn bottom_prompt(legal: &[Action]) -> Option<usize> {
    legal.iter().find_map(|a| match a {
        Action::BottomCards(ids) => Some(ids.len()),
        _ => None,
    })
}

/// Build a [`CombatPrompt`] from the pending decision, or `None` if it isn't a
/// combat decision. The four combat decisions are mutually exclusive (the
/// helpers each return empty unless that decision is pending), so the first
/// non-empty one wins. `state` is needed for attacker power / trample on the
/// damage-assignment prompt.
fn combat_prompt(state: &GameState, legal: &[Action]) -> Option<CombatPrompt> {
    let empty = || CombatPrompt {
        kind: CombatKind::Attackers,
        attackers: Vec::new(),
        blockers: Vec::new(),
        incoming: Vec::new(),
        damage: Vec::new(),
    };

    let atk = attacker_options(legal);
    if !atk.is_empty() {
        return Some(CombatPrompt {
            attackers: atk.into_iter()
                .map(|(id, defenders)| AttackerOption { id, defenders }).collect(),
            ..empty()
        });
    }
    let blk = blocker_options(legal);
    if !blk.is_empty() {
        let mut incoming: Vec<ObjectId> =
            blk.iter().flat_map(|(_, atkrs)| atkrs.iter().copied()).collect();
        incoming.sort_unstable();
        incoming.dedup();
        return Some(CombatPrompt {
            kind: CombatKind::Blockers,
            blockers: blk.into_iter()
                .map(|(id, can_block)| BlockerOption { id, can_block }).collect(),
            incoming,
            ..empty()
        });
    }
    let dmg = damage_targets(legal);
    if !dmg.is_empty() {
        // The engine lists the division that kills the most blockers first.
        let best: Vec<DamageAssignment> = legal.iter().find_map(|a| match a {
            Action::AssignCombatDamage { distributions } => Some(distributions.clone()),
            _ => None,
        }).unwrap_or_default();
        let amount = |attacker, t| best.iter().filter(|d| d.attacker == attacker)
            .flat_map(|d| &d.distribution).find(|(b, _)| *b == t).map_or(0, |(_, n)| *n);
        return Some(CombatPrompt {
            kind: CombatKind::AssignDamage,
            damage: dmg.into_iter().map(|(attacker, targets)| DamageGroup {
                attacker,
                power: state.computed_power(attacker).unwrap_or(0).max(0) as u32,
                trample: state.has_keyword(attacker, &KeywordAbility::Trample),
                lethal: targets.iter().map(|&t| lethal_assignment(state, attacker, t)).collect(),
                auto: targets.iter().map(|&t| amount(attacker, t)).collect(),
                targets,
            }).collect(),
            ..empty()
        });
    }
    None
}

/// Why an `apply_index` call could not be honored. Surfaced to the client as a
/// 400, never as a panic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyError {
    /// The game is over (or no decision has been surfaced yet) — nothing to apply.
    NoPendingDecision,
    /// The index was outside the current legal-action list.
    OutOfRange { index: usize, len: usize },
    /// The engine refused an action, and says why.
    Illegal(Illegal),
    /// A submitted combat declaration isn't legal. The frontend should
    /// re-prompt with the current options. `reason` says why.
    IllegalCombat { reason: String },
    /// Auto-tap was asked to play a card that can't be cast/played this turn even
    /// tapping out (it shouldn't have been clickable).
    NotPlayable { id: ObjectId },
    /// A London-mulligan bottom submission was malformed (wrong count, or an id
    /// not in the human's hand). `owed` is how many must be bottomed.
    IllegalBottom { owed: usize },
    /// The requesting seat tried to act when the pending decision belongs to a
    /// different seat (a networked client submitting out of turn). `awaiting` is
    /// the seat whose decision is actually pending, if any.
    NotYourTurn { seat: PlayerId, awaiting: Option<PlayerId> },
    /// A suggested play's action `step` is not legal in the position as it
    /// stands (the position moved on since the panel ranked it). Nothing was
    /// applied.
    StalePlan { step: usize },
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::NoPendingDecision => {
                write!(f, "no decision is pending (the game may be over) — start a new game")
            }
            ApplyError::OutOfRange { index, len } => {
                write!(f, "action index {index} out of range (0..{len})")
            }
            ApplyError::Illegal(why) => write!(f, "that move is not legal: {why}"),
            ApplyError::IllegalCombat { reason } => write!(f, "{reason}"),
            ApplyError::NotPlayable { id } => {
                write!(f, "card {id} can't be played this turn")
            }
            ApplyError::IllegalBottom { owed } => {
                write!(f, "choose exactly {owed} card(s) from your hand to bottom")
            }
            ApplyError::NotYourTurn { seat, awaiting } => match awaiting {
                Some(a) => write!(f, "it's not your turn (you are seat {seat}; seat {a} is to act)"),
                None => write!(f, "no decision is pending for seat {seat}"),
            },
            ApplyError::StalePlan { step } => {
                write!(f, "that suggested play no longer applies (step {step}) — the position has moved on")
            }
        }
    }
}

impl std::error::Error for ApplyError {}

/// Format a [`GameResult`] for the `game_over` banner. Mirrors the strings
/// [`view_state`] produces so the two paths agree.
pub fn format_result(r: &GameResult) -> String {
    match r {
        GameResult::Win(p) => format!("Win(P{p})"),
        GameResult::Draw => "Draw".to_string(),
        GameResult::Eliminated(p) => format!("Eliminated(P{p})"),
    }
}

// =============================================================================
// Match configuration — the "World Stage" spine
//
// Models a match as N identity-bearing SEATS so the same setup screen scales
// from a duel to a free-for-all and to networked play. The engine runs a
// two-player duel today (N-player gameplay is gated on separate engine work),
// so `GameCore::from_match_config` validates a two-seat match — but every type
// here is N-shaped, so widening it is data, not a redesign.
// =============================================================================

/// Who occupies a seat. Extensible by design: the local human names themselves
/// now; avatar / title / rating come later.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayerProfile {
    pub name: String,
}
impl Default for PlayerProfile {
    fn default() -> Self {
        Self { name: "You".to_string() }
    }
}

/// A deck's *presentation* identity, shown on the Stage. Every field is DERIVED
/// from the decklist by default (colors from the mana pips, a signature card
/// for the portrait, an archetype from the curve) and OVERRIDABLE by the
/// player — the server treats a hand-edited identity exactly like a derived
/// one, so manual naming / portrait-picking / retagging "just work".
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeckIdentity {
    /// Faction / deck name (defaults to the saved deck's name).
    pub name: String,
    /// Color heraldry (WUBRG bits; derived from mana costs, overridable).
    pub colors: ColorSet,
    /// Signature card whose art is the Stage portrait (derived, overridable).
    pub portrait: Option<CardId>,
    /// "aggro" | "midrange" | "control" — derived from the curve, overridable.
    pub archetype: String,
}
impl Default for DeckIdentity {
    fn default() -> Self {
        Self {
            name: "Unnamed Deck".to_string(),
            colors: ColorSet::default(),
            portrait: None,
            archetype: String::new(),
        }
    }
}

/// Derive the DEFAULT presentation identity for a decklist — the values the
/// player then overrides on the Stage. Operates on the full multiset (repeats
/// matter for the curve); unknown ids are skipped.
///
/// * `colors`  — union of every card's colors (WUBRG heraldry).
/// * `portrait`— the signature card: highest mana value among non-lands
///   (tie-broken by name for determinism).
/// * `archetype` — "aggro" / "midrange" / "control" from the non-land curve.
/// * `name`    — the supplied saved name, else a faction-style default built
///   from the color combo + archetype ("Boros Aggro", "Esper Control").
pub fn derive_deck_identity(
    reg: &CardRegistry, deck: &[CardId], name: Option<String>,
) -> DeckIdentity {
    use arcana_core::catalog::card_info;
    let infos: Vec<_> = deck.iter().filter_map(|&id| card_info(reg, id)).collect();

    let mut colors = ColorSet::default();
    for ci in &infos {
        for &c in &ci.colors {
            colors = colors | color_from_char(c);
        }
    }

    // Signature card: the biggest non-land bomb (deterministic tie-break).
    let portrait = infos.iter()
        .filter(|ci| !ci.is_land)
        .max_by(|a, b| a.mana_value.cmp(&b.mana_value).then_with(|| b.name.cmp(&a.name)))
        .map(|ci| ci.id);

    let nonland: Vec<&arcana_core::catalog::CardInfo> =
        infos.iter().filter(|ci| !ci.is_land).collect();
    let archetype = derive_archetype(&nonland);

    let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
        format!("{} {}", color_combo_name(colors), archetype_title(&archetype))
    });

    DeckIdentity { name, colors, portrait, archetype }
}

/// One WUBRG letter → its [`ColorSet`] bit (anything else → empty).
fn color_from_char(c: char) -> ColorSet {
    match c.to_ascii_uppercase() {
        'W' => ColorSet::white(),
        'U' => ColorSet::blue(),
        'B' => ColorSet::black(),
        'R' => ColorSet::red(),
        'G' => ColorSet::green(),
        _ => ColorSet::default(),
    }
}

/// Infer an archetype from the non-land curve. Heuristic, intentionally
/// simple — it just sets a sensible DEFAULT the player can retag:
/// * aggro   — low curve and creature-dense,
/// * control — top-heavy, or light on creatures and spell-dense,
/// * midrange— everything else.
fn derive_archetype(nonland: &[&arcana_core::catalog::CardInfo]) -> String {
    let n = nonland.len();
    if n == 0 {
        return "midrange".to_string();
    }
    let n_f = n as f64;
    let avg_mv = nonland.iter().map(|c| c.mana_value as f64).sum::<f64>() / n_f;
    let creature_ratio =
        nonland.iter().filter(|c| c.is_creature).count() as f64 / n_f;
    let spell_ratio =
        nonland.iter().filter(|c| c.is_instant || c.is_sorcery).count() as f64 / n_f;

    if avg_mv <= 2.5 && creature_ratio >= 0.5 {
        "aggro".to_string()
    } else if avg_mv >= 3.3 || (creature_ratio < 0.35 && spell_ratio >= 0.30) {
        "control".to_string()
    } else {
        "midrange".to_string()
    }
}

/// Title-case an archetype tag for the default deck name.
fn archetype_title(a: &str) -> &'static str {
    match a {
        "aggro" => "Aggro",
        "control" => "Control",
        _ => "Midrange",
    }
}

/// Faction-style name for a color combo — mono / guild / shard / wedge /
/// four-color (Nephilim) / five-color — the Civ-faction flavor on the Stage.
fn color_combo_name(colors: ColorSet) -> String {
    let order = [
        ('W', ColorSet::white()), ('U', ColorSet::blue()), ('B', ColorSet::black()),
        ('R', ColorSet::red()), ('G', ColorSet::green()),
    ];
    let present: String = order.iter()
        .filter(|(_, cs)| colors.0 & cs.0 != 0)
        .map(|(ch, _)| *ch)
        .collect();
    let name = match present.as_str() {
        "" => "Colorless",
        "W" => "Mono-White", "U" => "Mono-Blue", "B" => "Mono-Black",
        "R" => "Mono-Red", "G" => "Mono-Green",
        "WU" => "Azorius", "WB" => "Orzhov", "WR" => "Boros", "WG" => "Selesnya",
        "UB" => "Dimir", "UR" => "Izzet", "UG" => "Simic",
        "BR" => "Rakdos", "BG" => "Golgari", "RG" => "Gruul",
        "WUB" => "Esper", "WUR" => "Jeskai", "WUG" => "Bant",
        "WBR" => "Mardu", "WBG" => "Abzan", "WRG" => "Naya",
        "UBR" => "Grixis", "UBG" => "Sultai", "URG" => "Temur", "BRG" => "Jund",
        "WUBR" => "Yore", "WUBG" => "Witch", "WURG" => "Ink",
        "WBRG" => "Dune", "UBRG" => "Glint",
        "WUBRG" => "Five-Color",
        _ => return present, // unreachable given the WUBRG order
    };
    name.to_string()
}

/// WUBRG letters present in a [`ColorSet`], in canonical order — for rendering
/// color heraldry on the Stage (the frontend gets letters, not a raw bitmask).
fn color_letters(colors: ColorSet) -> Vec<char> {
    [('W', ColorSet::white()), ('U', ColorSet::blue()), ('B', ColorSet::black()),
     ('R', ColorSet::red()), ('G', ColorSet::green())]
        .iter()
        .filter(|(_, cs)| colors.0 & cs.0 != 0)
        .map(|(ch, _)| *ch)
        .collect()
}

/// The portrait card's name (for art lookup), resolved from its id.
fn portrait_name(reg: &CardRegistry, portrait: Option<CardId>) -> Option<String> {
    portrait.and_then(|id| arcana_core::catalog::card_info(reg, id)).map(|ci| ci.name)
}

/// A card the player can pick as their deck's portrait (id + display name).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CardRef {
    pub id: CardId,
    pub name: String,
}

/// A [`DeckIdentity`] plus the display extras the Stage needs but the canonical
/// type omits: the portrait card's NAME (for `/art`), the color letters (for
/// heraldry), and the deck's distinct non-land cards as portrait CANDIDATES
/// (biggest first) so the player can override the signature card. The frontend
/// posts back `identity`; the rest is render-only.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeckIdentityView {
    pub identity: DeckIdentity,
    pub portrait_name: Option<String>,
    pub colors: Vec<char>,
    pub portrait_candidates: Vec<CardRef>,
    /// The list's key in the kept games' rows ([`deckrecord::deck_key`]): how
    /// a page finds this deck's games.
    #[serde(default)]
    pub key: String,
}

/// Derive a deck's identity and wrap it with the Stage's display extras.
pub fn deck_identity_view(
    reg: &CardRegistry, deck: &[CardId], name: Option<String>,
) -> DeckIdentityView {
    let identity = derive_deck_identity(reg, deck, name);

    // Distinct non-land cards as portrait candidates, biggest mana value first
    // (then by name) — the player's signature-card picker.
    let mut seen = std::collections::HashSet::new();
    let mut cands: Vec<arcana_core::catalog::CardInfo> = Vec::new();
    for &id in deck {
        if seen.insert(id) {
            if let Some(ci) = arcana_core::catalog::card_info(reg, id) {
                if !ci.is_land {
                    cands.push(ci);
                }
            }
        }
    }
    cands.sort_by(|a, b| b.mana_value.cmp(&a.mana_value).then_with(|| a.name.cmp(&b.name)));
    let portrait_candidates = cands.into_iter()
        .map(|ci| CardRef { id: ci.id, name: ci.name })
        .collect();

    // Named as a saved game names its decks' cards, so the two keys agree.
    let names: Vec<String> = deck.iter()
        .map(|c| reg.get(*c).and_then(|d| reg.interner().resolve(d.name)).unwrap_or("").to_string())
        .collect();
    DeckIdentityView {
        key: deckrecord::deck_key(&names),
        portrait_name: portrait_name(reg, identity.portrait),
        colors: color_letters(identity.colors),
        portrait_candidates,
        identity,
    }
}

/// A preset AI rival shown on the World Stage — the Civ-leader gallery. A named
/// opponent with a deck, an agenda (flavor), a difficulty, and a derived deck
/// identity. Selecting one fills the opponent seat of a [`MatchConfig`] (as a
/// [`SeatSpec::Bot`]); the "custom deck" slot produces the same Bot seat from a
/// saved list, so personalities and custom decks share one code path. The
/// `portrait_name` / `colors` are render-only display extras (see
/// [`DeckIdentityView`]).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Personality {
    /// Stable key for the frontend (e.g. "pyromancer").
    pub id: String,
    pub profile: PlayerProfile,
    pub agenda: String,
    pub difficulty: Difficulty,
    /// The play-style the bot uses (derived from the deck) — shown as Stage flavor
    /// so a rival's temperament is visible, not just felt. See [`derive_playstyle`].
    pub playstyle: String,
    pub deck: Vec<CardId>,
    pub identity: DeckIdentity,
    pub portrait_name: Option<String>,
    pub colors: Vec<char>,
}

/// The built-in roster of AI rivals. Each is a mono-color creature deck of a
/// tuned curve with a flavorful name + agenda + difficulty; the deck identity
/// (colors / portrait / archetype) is DERIVED from the real deck, so the Stage
/// portrays each rival honestly even though the flavor is authored.
pub fn personalities(reg: &CardRegistry) -> Vec<Personality> {
    // (id, name, agenda, color, difficulty, curve cap)
    const ROSTER: [(&str, &str, &str, char, Difficulty, u32); 5] = [
        ("pyromancer", "The Pyromancer", "Burn fast, burn bright.", 'R', Difficulty::Normal, 4),
        ("wildspeaker", "The Wildspeaker", "The wilds answer my call.", 'G', Difficulty::Easy, 6),
        ("cleric", "The Cleric", "Stand behind the wall of faith.", 'W', Difficulty::Easy, 4),
        ("necromancer", "The Necromancer", "Death is only the beginning.", 'B', Difficulty::Normal, 5),
        ("tempest", "The Tempest", "The tide turns at my command.", 'U', Difficulty::Hard, 6),
    ];
    ROSTER.iter().map(|&(id, name, agenda, color, difficulty, cmc_max)| {
        let deck = arcana_ai::deckeval::mono_color_creature_deck(
            reg, color, /*distinct=*/ 12, /*n_spells=*/ 22, /*n_lands=*/ 18, cmc_max,
        ).cards;
        let identity = derive_deck_identity(reg, &deck, None);
        Personality {
            id: id.to_string(),
            profile: PlayerProfile { name: name.to_string() },
            agenda: agenda.to_string(),
            difficulty,
            playstyle: derive_playstyle(reg, &deck).label().to_string(),
            portrait_name: portrait_name(reg, identity.portrait),
            colors: color_letters(identity.colors),
            deck,
            identity,
        }
    }).collect()
}

/// Infer a bot's [`Playstyle`] from its deck so each rival (and any custom deck)
/// plays a style suited to what it's holding, with no config/frontend change:
/// red-leaning + a low curve → **Aggressive** (race), white/blue-leaning →
/// **Controlling** (stabilize / grind), else **Balanced**. A coarse-but-honest
/// heuristic — colour + curve are the cheapest reliable style signal.
pub fn derive_playstyle(reg: &CardRegistry, deck: &[CardId]) -> Playstyle {
    use arcana_core::types::Color;
    let (mut red, mut white, mut blue, mut cmc_sum, mut nonland) = (0u32, 0u32, 0u32, 0.0f32, 0u32);
    for &cid in deck {
        let Some(d) = reg.get(cid) else { continue };
        let c = d.initial_characteristics();
        if c.colors.contains(Color::Red) { red += 1; }
        if c.colors.contains(Color::White) { white += 1; }
        if c.colors.contains(Color::Blue) { blue += 1; }
        if !c.types.is_land() {
            cmc_sum += c.mana_value() as f32;
            nonland += 1;
        }
    }
    let avg_cmc = if nonland > 0 { cmc_sum / nonland as f32 } else { 3.0 };
    if red > 0 && red >= white && red >= blue && avg_cmc <= 3.5 {
        Playstyle::Aggressive
    } else if white + blue > red {
        Playstyle::Controlling
    } else {
        Playstyle::Balanced
    }
}

/// Bot strength dial → Monte-Carlo search budget.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Difficulty {
    Easy,
    #[default]
    Normal,
    Hard,
}

/// One seat of a match. A `#[serde(tag = "kind")]` enum so the Stage frontend
/// sends `{ "kind": "Bot", ... }`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum SeatSpec {
    /// The local human (this client).
    Local {
        #[serde(default)]
        profile: PlayerProfile,
        deck: Vec<CardId>,
        #[serde(default)]
        identity: DeckIdentity,
    },
    /// An AI rival — a named personality or a custom deck — at a difficulty.
    Bot {
        #[serde(default)]
        profile: PlayerProfile,
        #[serde(default)]
        agenda: String,
        deck: Vec<CardId>,
        #[serde(default)]
        identity: DeckIdentity,
        #[serde(default)]
        difficulty: Difficulty,
    },
    /// A networked human. The deck arrives over the wire; a stub until the
    /// multiplayer phase wires real transport.
    Network {
        #[serde(default)]
        profile: PlayerProfile,
        #[serde(default)]
        identity: DeckIdentity,
    },
}

/// Who takes the first turn.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum FirstPlayer {
    Seat { index: usize },
    Random,
}
impl Default for FirstPlayer {
    fn default() -> Self {
        FirstPlayer::Random
    }
}

/// A full match setup posted from the World Stage.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MatchConfig {
    pub seats: Vec<SeatSpec>,
    #[serde(default)]
    pub first_player: FirstPlayer,
    #[serde(default)]
    pub seed: u64,
}

/// Who goes first in a game of this seed when nobody was chosen to: a coin
/// flip, fair across seeds and the same each time for one.
pub(crate) fn coin_flip(seed: u64) -> PlayerId { (splitmix64(seed) & 1) as PlayerId }

/// Upper bound on a submitted deck — generous (Battle-of-Wits territory), but
/// it keeps a hostile client from posting an arbitrarily large list.
pub const MAX_DECK_SIZE: usize = 600;

/// One splitmix64 step — a cheap, well-mixed hash for deriving independent
/// bits from a seed (the first-player coin flip; NOT for secrets).
fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Validate a deck at the trust boundary (W-1/W-2): enough cards for an
/// opening hand, a sane upper bound, and every id registered. An unregistered
/// id must never reach the engine — `instantiate_card_object` panics on it by
/// contract, which would take the game thread (and with it the solo worker or
/// a networked match) down.
pub fn validate_deck(reg: &CardRegistry, deck: &[CardId]) -> Result<(), String> {
    if deck.len() < 7 {
        return Err(format!("a deck needs at least 7 cards; got {}", deck.len()));
    }
    if deck.len() > MAX_DECK_SIZE {
        return Err(format!(
            "a deck may have at most {MAX_DECK_SIZE} cards; got {}", deck.len()));
    }
    match deck.iter().find(|&&id| reg.get(id).is_none()) {
        Some(bad) => Err(format!("deck contains an unknown card id {bad}")),
        None => Ok(()),
    }
}

/// Run one game-thread command with panic containment (W-3/C-3): an engine or
/// card-script invariant panic becomes an error reply instead of killing the
/// thread (which previously 500'd the solo worker forever, or silently ended a
/// networked match). Containment is sound because `Session::apply` hands
/// `engine::step` a CLONE of the state — a panicked action unwinds before the
/// new state is stored, so the session stays at its pre-action state and the
/// game remains playable.
///
/// The panic need not be in the player's own action: that action may have
/// been applied and a bot's reply panicked after it. The game is then at the
/// last position that was reached, which is what the reply says, and
/// [`GameCore`] holds no cached decision until the next snapshot.
pub fn contain<T>(what: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            let msg = panic_text(p.as_ref());
            eprintln!("[arcana-web] {what}: contained a game-thread panic: {msg}");
            Err(format!("internal engine error (the game is at its last good position): {msg}"))
        }
    }
}

/// Put a newly built game on the table in place of `table`: `prepare` it
/// (the game store, the reviewer, the player's settings), take its first
/// snapshot under [`contain`], and only then replace the game that was there.
///
/// The first snapshot advances the session to the first human decision, and
/// when the bot is on the play that is the bot's search and every engine step
/// of its opening. A panic there is contained like any other, and the player
/// keeps the game they had.
pub fn deal(
    table: &mut GameCore, mut new: GameCore, what: &str, prepare: impl FnOnce(&mut GameCore),
) -> Result<StateResponse, String> {
    prepare(&mut new);
    let first = contain(what, || Ok(new.snapshot()))?;
    *table = new;
    Ok(first)
}

/// Best-effort text of a caught panic payload.
fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>().map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

/// What a player who is asked to order their triggered abilities can say
/// instead of picking them one by one ([`Session::leave_order`]). The snapshot
/// lists it after the legal actions.
pub const ANY_ORDER: &str = "Any order";

/// Explain why an attacker declaration was rejected, when we can. The common,
/// confusing case (CR 508.1a): a creature that MUST attack if able (Reckless
/// Brute / Goad / …) was left out — so "Declare no attackers" / a partial set is
/// illegal. Names those creatures; `None` when the cause is something else (the
/// caller then falls back to the generic "not legal" note).
fn illegal_attack_reason(
    state: &GameState, registry: &CardRegistry, seat: PlayerId, attackers: &[AttackerDeclaration],
) -> Option<String> {
    use std::collections::HashSet;
    let submitted: HashSet<ObjectId> = attackers.iter().map(|d| d.attacker).collect();
    let mut names: Vec<String> = state.objects.iter()
        .filter(|o| o.zone == arcana_core::zones::Zone::Battlefield
            && o.controller == seat
            && arcana_core::legal_actions::can_attack(state, o)
            && state.must_attack(o.id)
            && !submitted.contains(&o.id))
        .map(|o| registry.interner().resolve(o.characteristics.name)
            .filter(|s| !s.is_empty()).unwrap_or("A creature").to_string())
        .collect();
    names.sort();
    names.dedup();
    match names.len() {
        0 => None,
        1 => Some(format!("{} must attack this combat if able.", names[0])),
        _ => Some(format!("{} must attack this combat if able.", names.join(", "))),
    }
}

/// A seat as a saved game names it. A deck with no name of its own gets the one
/// the Stage would give it ("Boros Aggro").
fn saved_seat(
    reg: &CardRegistry, name: &str, identity: Option<&DeckIdentity>, deck: &[CardId],
    bot: Option<Difficulty>,
) -> SavedSeat {
    let derived = derive_deck_identity(reg, deck, None);
    let named = identity.map(|i| i.name.trim())
        .filter(|n| !n.is_empty() && *n != DeckIdentity::default().name);
    SavedSeat {
        name: name.to_string(),
        human: bot.is_none(),
        difficulty: bot.map(|d| format!("{d:?}")),
        deck: named.map_or(derived.name, str::to_string),
        colors: color_letters(derived.colors),
        life: 0,
    }
}

/// One in-progress game: a human (P0) vs a snappy Monte-Carlo bot (P1) on
/// mirrored sample decks. Holds the legal actions from the most recent human
/// decision so `/action` can resolve an index the browser sent back.
pub struct GameCore {
    reg: &'static CardRegistry,
    session: Session<'static>,
    /// Legal actions surfaced at the latest human decision, indexed by the
    /// `index` the frontend echoes back. Empty once the game is over.
    legal: Vec<Action>,
    /// The seat whose decision `legal` belongs to (the player to act), or `None`
    /// when no human decision is pending. With two networked humans sharing one
    /// `GameCore`, a client may only act when it owns the pending decision; this
    /// is what `*_for(seat, …)` validates against (`ApplyError::NotYourTurn`).
    awaiting: Option<PlayerId>,
    /// Per-seat cursor into `session.state().event_log`: how far each seat has
    /// been shown. `snapshot_for(seat)` emits the new slice as log lines and
    /// advances it. Seeded to the post-setup length so opening draws aren't
    /// replayed; per-seat so two networked clients each get their own stream.
    events_seen: Vec<usize>,
    /// Per-seat cursor into `session.abilities()`, as `events_seen` is.
    abilities_seen: Vec<usize>,
    /// Per-seat: the other players' hidden cards this seat has been shown as
    /// revealed.
    known_seen: Vec<Option<std::collections::HashSet<ObjectId>>>,
    /// Per-seat: what the other player did and this seat has yet to be told.
    /// The engine's event log has no line for it.
    told: [Vec<String>; 2],
    /// Who sits where and who went first, for the saved game. `None` in a
    /// networked match, which is not saved.
    origin: Option<Origin>,
    /// Where the game goes when it ends.
    keep: Option<Arc<GameStore>>,
    /// Who scores it once it is kept.
    reviewer: Option<Arc<review::Reviewer>>,
    /// What became of it, once it has ended.
    saved: Option<SaveNote>,
}

struct Origin {
    seats: Vec<SavedSeat>,
    first: PlayerId,
}

impl GameCore {
    /// A fresh per-seat event cursor seeded past `session`'s setup events.
    fn fresh_event_cursor(session: &Session<'static>) -> Vec<usize> {
        vec![session.state().event_log.len(); 2]
    }
}

impl GameCore {
    /// Build the snappy bot policy recommended for interactive play (Normal).
    fn make_bot(seed: u64, decks: Vec<DeckList>) -> Seat {
        Self::make_bot_with_difficulty(seed, Difficulty::Normal, decks)
    }

    /// Bot policy at a chosen [`Difficulty`] (balanced play-style) — the dial
    /// scales the Monte-Carlo search budget. See [`make_bot_styled`](Self::make_bot_styled).
    fn make_bot_with_difficulty(seed: u64, difficulty: Difficulty, decks: Vec<DeckList>) -> Seat {
        Self::make_bot_styled(seed, difficulty, Playstyle::Balanced, decks)
    }

    /// Bot policy at a chosen difficulty AND play-style. See [`bot_policy`](Self::bot_policy).
    fn make_bot_styled(seed: u64, difficulty: Difficulty, style: Playstyle, decks: Vec<DeckList>) -> Seat {
        Seat::Bot(Box::new(Self::bot_policy(seed, difficulty, style, decks)))
    }

    /// The bot's search. Difficulty scales the Monte-Carlo search budget
    /// (rollouts / depth cap / breadth); the [`Playstyle`] picks the value leaf
    /// the search maximizes, so rivals whose decks want to race / stabilize /
    /// grind actually play that way. Even "Hard" stays light enough to answer an
    /// HTTP request promptly. It rolls out from worlds sampled from what its
    /// seat can see, never from the true state: `decks` are the seats' starting
    /// decklists in seat order, which it is given, as at an open-decklist event,
    /// but not the opponent's hand or either library's order.
    fn bot_policy(seed: u64, difficulty: Difficulty, style: Playstyle, decks: Vec<DeckList>) -> ValueMcPolicy {
        let (rollouts, cap, candidates) = match difficulty {
            Difficulty::Easy => (2, 15, 6),
            Difficulty::Normal => (6, 25, 10),
            Difficulty::Hard => (20, 40, 16),
        };
        ValueMcPolicy::sampled_with_budget(
            style.leaf(), seed ^ 0xA5EED, rollouts, cap, candidates, decks)
    }

    /// Build a game from a [`MatchConfig`] (the World Stage's output). The
    /// config models N seats, but the engine runs a two-player duel today, so
    /// this requires exactly two seats: seat 0 the local human, seat 1 an AI
    /// opponent (a rival personality or a custom deck). Returns an error string
    /// the HTTP layer can surface (a `400`) rather than panicking on bad input.
    ///
    /// `first_player`: `Seat{index}` puts that seat on the play; `Random` is a
    /// real coin flip derived from the seed (W-7 — it used to only perturb the
    /// shuffle, silently always giving seat 0 the play).
    pub fn from_match_config(
        reg: &'static CardRegistry, cfg: &MatchConfig,
    ) -> Result<Self, String> {
        if cfg.seats.len() != 2 {
            return Err(format!(
                "a duel needs exactly two seats; got {}", cfg.seats.len()));
        }
        let (human_deck, human) = match &cfg.seats[0] {
            SeatSpec::Local { deck, profile, identity } => (deck.clone(), (profile, identity)),
            _ => return Err("seat 0 must be the local human".to_string()),
        };
        let (opp_deck, difficulty, bot) = match &cfg.seats[1] {
            SeatSpec::Bot { deck, difficulty, profile, identity, .. } =>
                (deck.clone(), *difficulty, (profile, identity)),
            SeatSpec::Network { .. } =>
                return Err("network opponents aren't supported yet".to_string()),
            SeatSpec::Local { .. } =>
                return Err("seat 1 must be an opponent, not a second local seat".to_string()),
        };
        validate_deck(reg, &human_deck).map_err(|e| format!("seat 0: {e}"))?;
        validate_deck(reg, &opp_deck).map_err(|e| format!("seat 1: {e}"))?;
        // Play/draw: `Seat{index}` puts that seat on the play; `Random` flips a
        // coin off the seed stream (deterministic given the seed, so a replay
        // reproduces; unbiased across seeds). `first` is clamped to a real seat.
        let (seed, first) = match cfg.first_player {
            FirstPlayer::Random => {
                let seed = cfg.seed ^ 0xF1257;
                (seed, coin_flip(seed))
            }
            FirstPlayer::Seat { index } => (cfg.seed, (index as u8).min(1)),
        };
        // The rival plays a style suited to its deck (race / stabilize / grind),
        // derived server-side so no config/frontend change is needed.
        let style = derive_playstyle(reg, &opp_deck);
        let origin = Origin {
            seats: vec![
                saved_seat(reg, &human.0.name, Some(human.1), &human_deck, None),
                saved_seat(reg, &bot.0.name, Some(bot.1), &opp_deck, Some(difficulty)),
            ],
            first,
        };
        let decks = vec![human_deck, opp_deck];
        let seats = vec![Seat::Human, Self::make_bot_styled(seed, difficulty, style, decks.clone())];
        let session = Session::new_first_player(decks, reg, seats, seed, first);
        Ok(Self { reg, events_seen: Self::fresh_event_cursor(&session), abilities_seen: Vec::new(), known_seen: Vec::new(), told: Default::default(), session, legal: Vec::new(), awaiting: None,
                  origin: Some(origin), keep: None, reviewer: None, saved: None })
    }

    /// Start a fresh game. `seed` controls the shuffle/RNG (the deck list itself
    /// is fixed by [`DECK_SEED`] so both seats play the same 40 cards).
    pub fn new(reg: &'static CardRegistry, seed: u64) -> Self {
        Self::new_with_deck(reg, seed, arcana_ai::deckeval::sample_deck(reg, DECK_SEED))
    }

    /// Start a fresh game where both seats play `deck` (a mirror match). Human in
    /// seat 0, snappy bot in seat 1.
    pub fn new_with_deck(reg: &'static CardRegistry, seed: u64, deck: Vec<CardId>) -> Self {
        Self::new_with_decks(reg, seed, deck.clone(), deck)
    }

    /// Start a fresh game where the human (seat 0) plays `human` and the bot
    /// (seat 1) plays `opponent` — the deckbuilder's "play my deck vs X".
    pub fn new_with_decks(
        reg: &'static CardRegistry, seed: u64, human: Vec<CardId>, opponent: Vec<CardId>,
    ) -> Self {
        let origin = Origin {
            seats: vec![saved_seat(reg, &PlayerProfile::default().name, None, &human, None),
                        saved_seat(reg, "The bot", None, &opponent, Some(Difficulty::Normal))],
            first: 0,
        };
        let decks = vec![human, opponent];
        let seats = vec![Seat::Human, Self::make_bot(seed, decks.clone())];
        let session = Session::new(decks, reg, seats, seed);
        Self { reg, events_seen: Self::fresh_event_cursor(&session), abilities_seen: Vec::new(), known_seen: Vec::new(), told: Default::default(), session, legal: Vec::new(), awaiting: None,
               origin: Some(origin), keep: None, reviewer: None, saved: None }
    }

    /// Start a networked duel: BOTH seats are human (no bot). Seat 0 plays
    /// `deck0`, seat 1 plays `deck1`, and `first` takes the first turn, which
    /// is the first thing each is told. Each client drives its own seat via the
    /// `*_for(seat, …)` API; see [`snapshot_for`](Self::snapshot_for).
    pub fn new_two_human(
        reg: &'static CardRegistry, seed: u64, deck0: Vec<CardId>, deck1: Vec<CardId>, first: PlayerId,
    ) -> Self {
        let seats = vec![Seat::Human, Seat::Human];
        let session = Session::new_first_player(vec![deck0, deck1], reg, seats, seed, first);
        let told = [0, 1].map(|seat| vec![if seat == first { "You go first" } else { "Opponent goes first" }.to_string()]);
        Self { reg, events_seen: Self::fresh_event_cursor(&session), abilities_seen: Vec::new(), known_seen: Vec::new(), told, session, legal: Vec::new(), awaiting: None,
               origin: None, keep: None, reviewer: None, saved: None }
    }

    /// Resume a two-human game from a persisted action transcript: build a fresh
    /// game with the same seed, decks and first player, then make the recorded moves again to the
    /// current state. Used to reconstruct in-progress networked matches after a
    /// server restart.
    ///
    /// Another build may have written the transcript, so the first move that
    /// is not legal in the position it is made in ends the attempt. The error
    /// names no card. A game that goes otherwise and stays legal to the last
    /// move is not noticed. `asks_order` is the transcript's
    /// ([`GameRecord::asks_order`](arcana_core::record::GameRecord::asks_order)).
    pub fn resume_two_human(
        reg: &'static CardRegistry, seed: u64, deck0: Vec<CardId>, deck1: Vec<CardId>,
        first: PlayerId, actions: &[Action], asks_order: bool,
    ) -> Result<Self, String> {
        let mut core = Self::new_two_human(reg, seed, deck0, deck1, first);
        let all = actions.len();
        let mut catchup = Catchup::new(asks_order);
        for (made, a) in actions.iter().enumerate() {
            let n = made + 1;
            while let Some(first) = catchup.missing(core.session.state()) {
                contain(&format!("before move {n} of {all}, made again"), || Ok(core.session.try_apply(&first)))
                    .map_err(|_| format!("the rules engine failed before move {n} of {all}"))?
                    .map_err(|_| format!("the order before move {n} of {all} is not legal in this version"))?;
            }
            let a = &catchup.renumber(a);
            if core.session.pending().is_none() {
                return Err(format!("the game is over after move {made} of {all}"));
            }
            contain(&format!("move {n} of {all}, made again"), || Ok(core.session.try_apply(a)))
                .map_err(|_| format!("the rules engine failed at move {n} of {all}"))?
                .map_err(|_| format!("move {n} of {all} is not legal in this version"))?;
        }
        core.events_seen = Self::fresh_event_cursor(&core.session); // don't replay logs
        core.told = Default::default();
        Ok(core)
    }

    /// The replayable transcript of the game so far (decks + seed + action log) —
    /// what the networked-match persistence writes to disk after each action.
    pub fn record(&self) -> &arcana_core::record::GameRecord {
        self.session.record()
    }

    /// Keep this game in `store` once it is over. The save happens before the
    /// reply that carries the result, which says what became of it
    /// ([`StateResponse::saved`]). Only a solo game is kept: a saved game shows
    /// both hands, and a networked one would need a rule for who may open it.
    pub fn keep_in(&mut self, store: Arc<GameStore>) {
        self.keep = store.enabled().then_some(store);
    }

    /// Have a game that is kept scored as soon as it is ([`review`]).
    pub fn review_in(&mut self, reviewer: Arc<review::Reviewer>) {
        self.reviewer = Some(reviewer);
    }

    /// Take up a saved solo game again before its move `upto`: the same
    /// decks, shuffle and seats, the game's first `upto` moves, and from
    /// there a new game against the same bot, which now draws on `bot_seed`
    /// and need not play as it did. Refused when this build no longer plays
    /// those moves as they were saved ([`review::replays`]).
    pub fn play_on(
        reg: &'static CardRegistry, summary: &savedgame::Summary, game: &savedgame::SavedGame,
        upto: usize, bot_seed: u64,
    ) -> Result<Self, String> {
        let solo = summary.seats.len() == 2 && summary.seats[0].human && !summary.seats[1].human;
        if !solo { return Err("only a game against the bot can be played on".into()); }
        review::replays(summary, game, reg, upto).map_err(|why| format!("This game can't be played on: {why}."))?;
        let decks = review::deck_ids(game, reg)?;
        let difficulty = match summary.seats[1].difficulty.as_deref() {
            Some("Easy") => Difficulty::Easy,
            Some("Hard") => Difficulty::Hard,
            _ => Difficulty::Normal,
        };
        let style = derive_playstyle(reg, &decks[1]);
        let origin = Origin { seats: summary.seats.clone(), first: summary.first };
        let seats = vec![Seat::Human, Self::make_bot_styled(bot_seed, difficulty, style, decks.clone())];
        let mut session = Session::new_first_player(decks, reg, seats, game.seed, summary.first);
        session.replay(&game.actions[..upto], game.asks_order);
        Ok(Self { reg, events_seen: Self::fresh_event_cursor(&session), abilities_seen: Vec::new(), known_seen: Vec::new(), told: Default::default(), session, legal: Vec::new(), awaiting: None,
                  origin: Some(origin), keep: None, reviewer: None, saved: None })
    }

    /// Save the finished game, the first time it is asked to. Nothing that goes
    /// wrong here reaches the reply: the player still gets the result.
    fn save_once(&mut self) {
        let (None, Some(store), Some(origin)) = (&self.saved, &self.keep, &self.origin) else { return };
        let done = contain("saving the game", || {
            let (summary, game) = savedgame::capture(
                self.session.record(), self.reg, origin.first, origin.seats.clone());
            if let Some(why) = &summary.incomplete {
                eprintln!("[arcana-web] game {}: {why}", summary.id);
            }
            store.save(&summary, &game).map(|()| summary.id)
        });
        self.saved = Some(match done {
            Ok(id) => {
                if let Some(r) = &self.reviewer { r.ask(&id); }
                SaveNote::Id(id)
            }
            Err(e) => {
                eprintln!("[arcana-web] {e}");
                SaveNote::Error(e)
            }
        });
    }

    /// Read-only access to the registry (for callers that build a replacement
    /// `GameCore` on `/new`).
    pub fn registry(&self) -> &'static CardRegistry {
        self.reg
    }

    /// Set the solo human's auto-pass level (smart default / full control).
    pub fn set_auto_pass(&mut self, level: arcana_ai::session::AutoPass) {
        self.set_auto_pass_for(HUMAN, level);
    }

    /// As [`set_auto_pass`](Self::set_auto_pass) for a specific seat
    /// (networked): the level is per seat, so one player's choice never
    /// changes how the other's windows surface.
    pub fn set_auto_pass_for(&mut self, seat: PlayerId, level: arcana_ai::session::AutoPass) {
        self.session.set_auto_pass(seat, level);
    }

    /// `seat`'s auto-pass level.
    pub fn auto_pass_for(&self, seat: PlayerId) -> arcana_ai::session::AutoPass {
        self.session.auto_pass(seat)
    }

    /// Set `seat`'s stops ([`arcana_ai::session::Stops`]).
    pub fn set_stops_for(&mut self, seat: PlayerId, stops: arcana_ai::session::Stops) {
        self.session.set_stops(seat, stops);
    }

    /// `seat`'s stops.
    pub fn stops_for(&self, seat: PlayerId) -> arcana_ai::session::Stops {
        self.session.stops(seat)
    }

    /// Arm the one-shot "pass until \<phase\>" skip for the solo human and
    /// advance — see [`arcana_ai::session::PassUntil`] for the stop/interrupt
    /// contract. Returns the state at the stop point (or interrupt).
    pub fn pass_until(&mut self, target: arcana_ai::session::PassUntil) -> StateResponse {
        self.pass_until_for(HUMAN, target)
    }

    /// As [`pass_until`](Self::pass_until) for a specific seat (networked). The
    /// directive persists on the shared session, so `seat`'s windows keep being
    /// consumed as the OPPONENT's actions drive the game forward between this
    /// seat's requests.
    pub fn pass_until_for(
        &mut self, seat: PlayerId, target: arcana_ai::session::PassUntil,
    ) -> StateResponse {
        if self.awaiting == Some(seat) {
            self.legal = Vec::new();
            self.awaiting = None;
        }
        self.session.set_pass_until(seat, Some(target));
        self.snapshot_for(seat)
    }

    /// Backward-compatible snapshot from the local human's seat ([`HUMAN`]) —
    /// the solo vs-AI path. See [`snapshot_for`](Self::snapshot_for).
    pub fn snapshot(&mut self) -> StateResponse {
        self.snapshot_for(HUMAN)
    }

    /// Drive the session through all bot + trivial decisions, then project the
    /// game from `seat`'s perspective into a [`StateResponse`].
    ///
    /// Idempotent while a human decision is pending: `advance` re-surfaces the
    /// same decision without mutating, so polling `/state` is safe — and two
    /// networked clients can each poll their own `seat` against the one game.
    ///
    /// When the pending decision belongs to `seat`, the response carries that
    /// seat's legal actions / combat / mulligan prompts. When it belongs to the
    /// OTHER seat, `seat` sees its own board (own hand visible, opponent's
    /// hidden) with no actions — a "waiting for opponent" view.
    pub fn snapshot_for(&mut self, seat: PlayerId) -> StateResponse {
        let mut looking = Vec::new();
        let (view, table) = match self.session.advance() {
            Turn::AwaitingHuman { player, view, legal, .. } => {
                self.legal = legal;
                self.awaiting = Some(player);
                if player == seat {
                    // This client is the one to act.
                    let mut vs = view_state(&view.state, self.reg, seat, &self.legal);
                    // `view.state` keeps the cards a search may find and
                    // blanks the rest of the library; the picker lists the
                    // whole searched zone, so recompute it from the
                    // authoritative state (ids are preserved).
                    vs.choice = build_choice_view(
                        self.session.state(), self.reg, seat, &self.legal);
                    // So does a scry: show its cards, and name them in the
                    // answers.
                    let state = self.session.state();
                    looking = looked_at(state, seat).into_iter()
                        .map(|id| object_view(state, self.reg, id)).collect();
                    if !looking.is_empty() {
                        for (said, action) in vs.legal.iter_mut().zip(&self.legal) {
                            if matches!(action, Action::SubmitResolutionChoice { .. }) {
                                said.label = arcana_core::render::render_action(action, state, self.reg);
                            }
                        }
                    }
                    if self.session.may_leave_order(seat) {
                        vs.legal.push(ActionView { index: self.legal.len(), label: ANY_ORDER.into(),
                            source: None, targets: Vec::new(), mana: false });
                    }
                    (vs, table_for(&view.state, self.reg))
                } else {
                    // The other seat is to act — project this seat's own view
                    // (its hand visible, opponent's hidden) with no actions.
                    let projected = project(self.session.state(), seat);
                    (view_state(&projected.state, self.reg, seat, &[]), table_for(&projected.state, self.reg))
                }
            }
            Turn::GameOver(result) => {
                self.legal = Vec::new();
                self.awaiting = None;
                let projected = project(self.session.state(), seat);
                let mut vs = view_state(&projected.state, self.reg, seat, &[]);
                if vs.game_over.is_none() {
                    vs.game_over = Some(format_result(&result));
                }
                self.save_once();
                (vs, table_for(&projected.state, self.reg))
            }
        };
        let recent = self
            .session
            .recent_actions()
            .iter()
            .map(|(p, d)| RecentAction { player: *p, description: d.clone() })
            .collect();
        // Combat / mulligan prompts only belong to the seat whose decision is
        // pending; a waiting client must not be shown the actor's prompt.
        let is_my_turn = self.awaiting == Some(seat);
        let combat = if is_my_turn { combat_prompt(self.session.state(), &self.legal) } else { None };
        let bottom = if is_my_turn { bottom_prompt(&self.legal) } else { None };
        let eval = eval_for(self.session.state(), seat);
        let library = library_stats(self.session.state(), self.reg, seat);
        let card_power = card_power_for(self.session.state(), seat);
        let (events, seen) = self.drain_events(seat);
        let names = self.origin.iter().flat_map(|o| o.seats.iter().map(|s| s.name.clone())).collect();
        let stops = self.session.stops(seat).code();
        let shown = is_my_turn && self.session.shown_only(seat);
        let state = self.session.state();
        let can_attack = state.turn.active_player == seat
            && state.objects.objects_in_zone(arcana_core::zones::Zone::Battlefield)
                .any(|o| o.controller == seat && arcana_core::legal_actions::can_attack(state, o));
        StateResponse { view, recent, eval, library, combat, bottom, card_power, events,
                        saved: self.saved.clone(), table, looking, names, stops, shown, can_attack, ways: Vec::new(), helpers: Vec::new(), seen }
    }

    /// Notable resolved events since `seat` last saw the state, as log lines from
    /// its perspective; advances that seat's cursor. Empty on a no-op poll.
    ///
    /// Delivery contract (W-6): each line is drained into exactly ONE response
    /// per seat. A seat's REST replies and WS pushes all terminate at the same
    /// client, so lines arrive exactly once regardless of which channel carried
    /// them; a response lost in transit loses its lines. That's accepted: these
    /// are cosmetic log lines — `view` is always a complete snapshot, so game
    /// STATE never depends on event delivery.
    ///
    /// With the lines, what the table shows a moment ([`Seen`]), drained the
    /// same way: a seat is shown each thing once.
    fn drain_events(&mut self, seat: PlayerId) -> (Vec<String>, Vec<Seen>) {
        use arcana_core::events::GameEvent;
        use arcana_core::zones::Zone;
        let idx = seat as usize;
        let log_len = self.session.state().event_log.len();
        while self.events_seen.len() <= idx { self.events_seen.push(log_len); }
        let start = self.events_seen[idx].min(log_len);
        self.events_seen[idx] = log_len;
        let state = self.session.state();
        let lines = self.told.get_mut(idx).map(std::mem::take).unwrap_or_default().into_iter()
            .chain(state.event_log[start..].iter()
                .filter_map(|e| arcana_core::render::describe_event(e, state, self.reg, seat)))
            .collect();

        let mut seen = Vec::new();
        // The opponents' spells that were cast and have left the stack (one
        // still there is on the table already): the card, where it is now.
        for e in &state.event_log[start..] {
            let GameEvent::SpellCast { object_id, controller, .. } = e else { continue };
            if *controller == seat { continue; }
            let mut id = *object_id;
            for z in &state.event_log[start..] {
                if let GameEvent::ZoneChange { object_id: was, new_id, .. } = z { if *was == id { id = *new_id; } }
            }
            let Some(o) = state.objects.get(id) else { continue };
            if o.zone == Zone::Stack || o.status.face_down { continue; }
            seen.push(Seen { by: *controller, how: "cast".into(), card: object_view(state, self.reg, id), text: None });
        }
        // The opponents' abilities that went on the stack and have left it
        // (one still there is on the table already).
        let abilities = self.session.abilities();
        while self.abilities_seen.len() <= idx { self.abilities_seen.push(abilities.len()); }
        let from = self.abilities_seen[idx].min(abilities.len());
        self.abilities_seen[idx] = abilities.len();
        for a in &abilities[from..] {
            if a.by == seat || state.stack.iter().any(|e| e.id == a.id) { continue; }
            seen.push(Seen { by: a.by, how: (if a.triggered { "trigger" } else { "ability" }).into(),
                             card: a.card.clone(), text: Some(a.text.clone()).filter(|t| !t.is_empty()) });
        }
        // Cards that left a hidden zone for a public one, or came back from a
        // graveyard to a hand. Your own hand's cards you knew already.
        for e in &state.event_log[start..] {
            let GameEvent::ZoneChange { from, to, new_id, .. } = e else { continue };
            let how = match (*from, *to) {
                (Zone::Library(_), Zone::Graveyard(_)) => "mill",
                (Zone::Library(_), Zone::Exile) => "exile",
                (Zone::Library(_), Zone::Battlefield) => "battlefield",
                (Zone::Hand(p), Zone::Graveyard(_)) if p != seat => "discard",
                (Zone::Hand(p), Zone::Exile) if p != seat => "exile_hand",
                (Zone::Graveyard(_), Zone::Hand(_)) => "hand",
                _ => continue,
            };
            // Moved on since, or face down: nothing to show.
            let Some(o) = state.objects.get(*new_id) else { continue };
            if o.status.face_down { continue; }
            let by = from.owner().expect("a library, hand or graveyard has an owner");
            seen.push(Seen { by, how: how.into(), card: object_view(state, self.reg, *new_id), text: None });
        }
        // The other players' hidden cards this seat has come to know: revealed.
        let known = &state.player(seat).known_cards;
        let hidden = |p: PlayerId| state.objects.objects_in_zone(Zone::Hand(p))
            .chain(state.objects.objects_in_zone(Zone::Library(p)))
            .map(|o| o.id).filter(|id| known.contains(id)).collect::<Vec<_>>();
        let others: Vec<PlayerId> = (0..state.num_players() as PlayerId).filter(|&p| p != seat).collect();
        if self.known_seen.len() <= idx { self.known_seen.resize_with(idx + 1, Default::default); }
        let shown = self.known_seen[idx].get_or_insert_with(|| others.iter().flat_map(|&p| hidden(p)).collect());
        for &p in &others {
            for id in hidden(p) {
                if shown.insert(id) {
                    seen.push(Seen { by: p, how: "reveal".into(), card: object_view(state, self.reg, id), text: None });
                }
            }
        }
        (lines, seen)
    }

    /// Rank the human's current legal actions by value-MC lookahead for the
    /// play screen's coach mode (see
    /// `arcana_ai::search::ValueMcPolicy::rank_actions`). Returns `[]` unless
    /// the human faces a real (≥2-way) choice. `deep` trades a bigger rollout
    /// budget for a closer look (the panel's "deepen" control).
    ///
    /// Reads the cached `legal` from the last [`snapshot`](Self::snapshot) (same
    /// invariant `/action` relies on). Rollouts start from worlds sampled from
    /// what the seat can see, as the bot's do: both starting decklists are
    /// treated as public, the opponent's hand and either library's order are
    /// not, so in a networked duel neither player's panel reads the other's
    /// hand.
    pub fn suggest(&self, deep: bool) -> Vec<Suggestion> {
        self.suggest_for(HUMAN, deep)
    }

    /// As [`suggest`](Self::suggest) but ranked from `seat`'s perspective. Only
    /// meaningful when the cached `legal` belongs to `seat` (its decision is
    /// pending); returns `[]` otherwise.
    pub fn suggest_for(&self, seat: PlayerId, deep: bool) -> Vec<Suggestion> {
        if self.legal.len() <= 1 || self.awaiting != Some(seat) {
            return Vec::new();
        }
        let state = self.session.state();
        // Snappy auto budget vs a heavier "deepen" budget.
        let (rollouts, cap, candidates) = if deep { (20, 40, 16) } else { (8, 30, 12) };
        ValueMcPolicy::sampled_with_budget(
            Box::new(MaterialValue), SUGGEST_SEED, rollouts, cap, candidates,
            self.session.record().decks.clone(),
        )
        .rank_actions(state, self.reg, seat, &self.legal)
        .into_iter()
        .map(|s| {
            let play = s.index >= self.legal.len();
            let last = s.plan.last().expect("a line takes an action");
            Suggestion {
                source: action_source(last),
                targets: action_targets(last),
                sends: match last {
                    Action::DeclareAttackers { attackers } =>
                        Some(attackers.iter().map(|a| (a.attacker, None)).collect()),
                    Action::DeclareBlockers { blockers } =>
                        Some(blockers.iter().map(|b| (b.blocker, Some(b.blocking))).collect()),
                    _ => None,
                },
                index: s.index,
                // A play reads as the cast or activation it ends in.
                label: arcana_core::render::render_action(last, state, self.reg),
                value: s.value,
                win_pct: s.win_pct,
                plan: play.then_some(s.plan),
            }
        })
        .collect()
    }

    /// Apply a suggested play (a [`Suggestion`]'s `plan`) for the human. See
    /// [`apply_plan_for`](Self::apply_plan_for).
    pub fn apply_plan(&mut self, plan: &[Action]) -> Result<StateResponse, ApplyError> {
        self.apply_plan_for(HUMAN, plan)
    }

    /// Apply a play for `seat`, a suggested one or a way it chose. The engine
    /// checks each action against the rules, not the list, which doesn't have
    /// every set of creatures or cards that may help to pay. The whole plan
    /// is first tried on a copy with `seat` deciding throughout, so a stale
    /// one is refused with [`ApplyError::StalePlan`] and changes nothing.
    pub fn apply_plan_for(&mut self, seat: PlayerId, plan: &[Action]) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        if plan.is_empty() {
            return Err(ApplyError::StalePlan { step: 0 });
        }
        let mut sim = self.session.state().clone();
        for (step, a) in plan.iter().enumerate() {
            let (next, y) = arcana_core::engine::try_step(&sim, a.clone(), self.reg)
                .map_err(|_| ApplyError::StalePlan { step })?;
            sim = next;
            let deciding = matches!(y, arcana_core::engine::EngineYield::PendingDecision { player, .. } if player == seat);
            if !deciding && step + 1 < plan.len() { return Err(ApplyError::StalePlan { step: step + 1 }); }
        }
        let mut resp = None;
        for (step, a) in plan.iter().enumerate() {
            self.ensure_turn(seat)?;
            self.apply_to_session(a.clone()).map_err(|_| ApplyError::StalePlan { step })?;
            resp = Some(self.snapshot_for(seat));
        }
        Ok(resp.expect("the plan is not empty"))
    }

    /// Apply the human's chosen action by its `index` into the legal list from
    /// the most recent [`snapshot`](Self::snapshot), then advance and snapshot
    /// again. Returns the new state, or an [`ApplyError`] for a stale/out-of-range
    /// index or a finished game — never panics on bad input. One index past the
    /// list is [`ANY_ORDER`], while the snapshot offers it.
    pub fn apply_index(&mut self, index: usize) -> Result<StateResponse, ApplyError> {
        self.apply_index_for(HUMAN, index)
    }

    /// As [`apply_index`](Self::apply_index) but for a specific `seat`: rejects
    /// the call with [`ApplyError::NotYourTurn`] unless the pending decision
    /// belongs to `seat` (so a networked client can't act out of turn).
    pub fn apply_index_for(&mut self, seat: PlayerId, index: usize) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        if index == self.legal.len() && self.session.may_leave_order(seat) {
            self.session.leave_order(seat);
            (self.legal, self.awaiting) = (Vec::new(), None);
            return Ok(self.snapshot_for(seat));
        }
        let action = self
            .legal
            .get(index)
            .cloned()
            .ok_or(ApplyError::OutOfRange { index, len: self.legal.len() })?;
        self.apply_to_session(action).map_err(ApplyError::Illegal)?;
        Ok(self.snapshot_for(seat))
    }

    /// Apply `action` to the session and forget the cached decision, which
    /// belonged to the position the action has just left. The next
    /// [`snapshot_for`](Self::snapshot_for) caches the new one. If that
    /// snapshot never completes (a bot's reply panics and is contained), a
    /// repeated request finds no pending decision instead of indexing the
    /// old list into the new position. An action the engine refuses or panics
    /// on leaves session and cache as they were, so it can be answered again.
    fn apply_to_session(&mut self, action: Action) -> Result<(), Illegal> {
        // Declarations are public, and so is how many cards go to the bottom.
        // Which cards they are is not (CR 103.5, 402.3).
        let line = match &action {
            Action::MulliganKeep => Some("Opponent keeps their hand".to_string()),
            Action::MulliganAgain => Some("Opponent takes a mulligan".to_string()),
            Action::BottomCards(cards) => Some(format!("Opponent puts {} card{} on the bottom of their library",
                cards.len(), if cards.len() == 1 { "" } else { "s" })),
            _ => self.line_for_the_other(&action),
        };
        self.session.try_apply(&action)?;
        if let (Some(line), Some(by)) = (line, self.awaiting) {
            for (seat, told) in self.told.iter_mut().enumerate() {
                if seat != by as usize { told.push(line.clone()); }
            }
        }
        self.legal = Vec::new();
        self.awaiting = None;
        Ok(())
    }

    /// What the other player's log says of `action`, about to be made by the
    /// seat to act, once the opening hands are settled. Nothing in a solo
    /// game, where the session reports the bot's moves and the bot reads no log.
    fn line_for_the_other(&self, action: &Action) -> Option<String> {
        if self.origin.is_some() { return None; }
        moves::line(self.session.state(), self.reg, self.awaiting?, action)
    }

    /// Guard a seat-scoped mutation: the game must have a pending decision and it
    /// must belong to `seat`.
    fn ensure_turn(&self, seat: PlayerId) -> Result<(), ApplyError> {
        if self.legal.is_empty() {
            return Err(ApplyError::NoPendingDecision);
        }
        if self.awaiting != Some(seat) {
            return Err(ApplyError::NotYourTurn { seat, awaiting: self.awaiting });
        }
        Ok(())
    }

    /// Apply an incremental combat declaration built by the frontend. The
    /// engine checks it against the rules, not the cached list, which is
    /// complete only up to 1,024 declarations; it also refuses one sent
    /// outside its step. Returns [`ApplyError::IllegalCombat`] if the set
    /// isn't a legal declaration, so the frontend can re-prompt.
    pub fn apply_combat(&mut self, sub: CombatSubmission) -> Result<StateResponse, ApplyError> {
        self.apply_combat_for(HUMAN, sub)
    }

    /// As [`apply_combat`](Self::apply_combat) but for a specific `seat`
    /// (validated against the pending decision).
    pub fn apply_combat_for(&mut self, seat: PlayerId, sub: CombatSubmission) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        if let Err(why) = self.apply_to_session(sub.clone().into()) {
            // Name the creature that must attack and was left out.
            let named = match &sub {
                CombatSubmission::Attackers { attackers } =>
                    illegal_attack_reason(self.session.state(), self.reg, seat, attackers),
                _ => None,
            };
            return Err(ApplyError::IllegalCombat {
                reason: named.unwrap_or_else(|| format!("that is not legal: {why} — pick again")),
            });
        }
        Ok(self.snapshot_for(seat))
    }

    /// Select a card to play it: the mana is tapped and the card is cast or
    /// played when there is one way to do it and nothing to choose. Otherwise
    /// nothing changes and the answer carries the ways ([`Way`]): every target,
    /// every X that can be paid for, each with its own taps. Returns
    /// [`ApplyError::NotPlayable`] if it can't be played now. See
    /// [`arcana_core::legal_actions::auto_tap_ways`].
    pub fn auto_tap_and_cast(&mut self, target: ObjectId) -> Result<StateResponse, ApplyError> {
        self.auto_tap_and_cast_for(HUMAN, target)
    }

    /// As [`auto_tap_and_cast`](Self::auto_tap_and_cast) but for a specific `seat`.
    pub fn auto_tap_and_cast_for(&mut self, seat: PlayerId, target: ObjectId) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        let found = self.ways_to_cast(seat, target, &PayWish::default());
        // What helps to pay is the player's to choose.
        let helpers = self.helpers(seat, target);
        let resp = if helpers.is_empty() { self.do_or_offer(seat, found) } else { self.offer(seat, found) };
        resp.map(|r| StateResponse { helpers, ..r }).ok_or(ApplyError::NotPlayable { id: target })
    }

    /// The ways to play a card paid for as `wish` says: the answer to a player
    /// who, shown what a way would tap, holds some of it back, or names the
    /// creatures, artifacts or graveyard cards that help to pay. It only ever
    /// offers. Nothing is tapped or played, even when one way is left with
    /// nothing to choose, because the player is in the middle of choosing.
    /// [`ApplyError::NotPlayable`] when what isn't kept can't pay for it. A
    /// set of helpers that doesn't pay is no error: the answer has no ways,
    /// and the player goes on choosing.
    pub fn ways_to_cast_paying(&mut self, seat: PlayerId, target: ObjectId, wish: &PayWish) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        let found = self.ways_to_cast(seat, target, wish);
        let helpers = self.helpers(seat, target);
        let choosing = wish.with.is_some() && !helpers.is_empty();
        match self.offer(seat, found) {
            Some(resp) => Ok(StateResponse { helpers, ..resp }),
            None if choosing => Ok(StateResponse { helpers, ..self.snapshot_for(seat) }),
            None => Err(ApplyError::NotPlayable { id: target }),
        }
    }

    /// What could be tapped or exiled to help `seat`, who has priority, pay
    /// for `target`.
    fn helpers(&self, seat: PlayerId, target: ObjectId) -> Vec<ObjectId> {
        let state = self.session.state();
        if state.priority_player() != seat { return Vec::new(); }
        arcana_core::legal_actions::helpers_to_cast(state, self.reg, target)
    }

    fn ways_to_cast(&self, seat: PlayerId, target: ObjectId, wish: &PayWish) -> Vec<(Vec<Action>, Action, String)> {
        let reg = self.reg;
        let state = self.session.state();
        let cost = state.objects.get(target).and_then(|o| o.characteristics.mana_cost.clone());
        // What is named helps by itself, and isn't tapped for mana first.
        let spoken_for = |id: ObjectId| wish.keep.contains(&id) || wish.with.iter().flatten().any(|&c| c == id);
        arcana_core::legal_actions::auto_tap_ways(state, reg, seat, cost.as_ref(),
            |sim, legal| match &wish.with {
                Some(cards) => arcana_core::legal_actions::casts_helped_by(sim, reg, target, cards),
                None => legal.iter().filter(|a| matches!(a,
                    Action::CastSpell { object_id, .. } | Action::PlayLand { object_id, .. } if *object_id == target)
                    && !helped_by(a).iter().any(|c| wish.keep.contains(c)))
                    .cloned().collect(),
            },
            |a| !action_source(a).is_some_and(spoken_for),
            |sim, a| arcana_core::render::render_action(a, sim, reg))
    }

    /// Make the mana and do the play when `found` holds one way with nothing
    /// to choose. Otherwise change nothing and answer with the ways, each
    /// with its plan: the player chooses, then sends that plan to `/play`. A
    /// target is always chosen, even the only one, and so is an X, even when
    /// only X = 0 can be paid for; nothing is tapped for a play the player may
    /// still call off. `None` when there is no way at all.
    fn do_or_offer(&mut self, seat: PlayerId, found: Vec<(Vec<Action>, Action, String)>) -> Option<StateResponse> {
        let nothing_to_choose = found.len() == 1
            && action_targets(&found[0].1).is_empty() && chosen_x(&found[0].1).is_none();
        if !nothing_to_choose { return self.offer(seat, found); }
        for (taps, play, _) in found {
            for action in taps.into_iter().chain([play]) {
                self.apply_to_session(action).expect("the ways to play it are legal");
            }
        }
        Some(self.snapshot_for(seat))
    }

    /// Answer with the ways in `found` and change nothing. `None` when there
    /// is none.
    fn offer(&mut self, seat: PlayerId, found: Vec<(Vec<Action>, Action, String)>) -> Option<StateResponse> {
        if found.is_empty() { return None; }
        let ways = found.into_iter().enumerate().map(|(index, (taps, play, label))| Way {
            view: ActionView { index, label, source: action_source(&play), targets: action_targets(&play), mana: false },
            x: chosen_x(&play),
            taps: taps.iter().filter_map(action_source).collect(),
            with: helped_by(&play),
            plan: taps.into_iter().chain([play]).collect(),
        }).collect();
        let mut resp = self.snapshot_for(seat);
        resp.ways = ways;
        Some(resp)
    }

    /// Select a permanent to use an ability of it that is not a mana ability:
    /// as [`auto_tap_and_cast`](Self::auto_tap_and_cast), with each of its
    /// abilities, each target and each X as a way.
    pub fn auto_tap_and_activate(&mut self, source: ObjectId) -> Result<StateResponse, ApplyError> {
        self.auto_tap_and_activate_for(HUMAN, source)
    }

    /// As [`auto_tap_and_activate`](Self::auto_tap_and_activate) but for a specific `seat`.
    pub fn auto_tap_and_activate_for(&mut self, seat: PlayerId, source: ObjectId) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        let found = self.ways_to_activate(seat, source, &[]);
        self.do_or_offer(seat, found).ok_or(ApplyError::NotPlayable { id: source })
    }

    /// The ways to use a permanent's abilities with those in `keep` left
    /// untapped, as [`ways_to_cast_paying`](Self::ways_to_cast_paying) offers
    /// a card's.
    pub fn ways_to_activate_keeping(&mut self, seat: PlayerId, source: ObjectId, keep: &[ObjectId]) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        let found = self.ways_to_activate(seat, source, keep);
        self.offer(seat, found).ok_or(ApplyError::NotPlayable { id: source })
    }

    fn ways_to_activate(&self, seat: PlayerId, source: ObjectId, keep: &[ObjectId]) -> Vec<(Vec<Action>, Action, String)> {
        let reg = self.reg;
        let state = self.session.state();
        arcana_core::legal_actions::auto_tap_ways(state, reg, seat, None,
            |_, legal| legal.iter().filter(|a| matches!(a, Action::ActivateAbility { source: s, .. } if *s == source)
                && !arcana_core::legal_actions::is_mana_activation(state, a, reg)).cloned().collect(),
            |a| !action_source(a).is_some_and(|s| keep.contains(&s)),
            |sim, a| arcana_core::render::render_action(a, sim, reg))
    }

    /// Apply a London-mulligan bottoming: put the chosen `ids` on the bottom of
    /// the human's library (the rest is their opening hand). The engine refuses a
    /// number that isn't owed and a card that isn't in the hand, which comes
    /// back as [`ApplyError::IllegalBottom`].
    pub fn bottom_cards(&mut self, ids: Vec<ObjectId>) -> Result<StateResponse, ApplyError> {
        self.bottom_cards_for(HUMAN, ids)
    }

    /// As [`bottom_cards`](Self::bottom_cards) but for a specific `seat`.
    pub fn bottom_cards_for(&mut self, seat: PlayerId, ids: Vec<ObjectId>) -> Result<StateResponse, ApplyError> {
        self.ensure_turn(seat)?;
        let owed = bottom_prompt(&self.legal).ok_or(ApplyError::NoPendingDecision)?;
        self.apply_to_session(Action::BottomCards(ids)).map_err(|_| ApplyError::IllegalBottom { owed })?;
        Ok(self.snapshot_for(seat))
    }

    /// The seat whose decision is currently pending (the player to act), or
    /// `None` if the game is over / no human decision is up. Networked routing
    /// uses this to tell a polling client whether it's their turn.
    pub fn awaiting_seat(&self) -> Option<PlayerId> {
        self.awaiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A leaked registry mirrors the server's `'static` app-state strategy.
    fn leaked_catalog() -> &'static CardRegistry {
        Box::leak(Box::new(arcana_cards::build_catalog()))
    }

    fn keeping(keep: &[ObjectId]) -> PayWish { PayWish { keep: keep.to_vec(), with: None } }

    /// Omitting a creature that MUST attack (Reckless Brute / Goad) yields a
    /// clear, named reason instead of a bare "not legal".
    #[test]
    fn omitting_a_must_attack_creature_explains_why() {
        use arcana_core::layers::{ContinuousEffect, Duration};
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::types::TypeLine;
        use arcana_core::zones::Zone;
        let reg = leaked_catalog();
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        let mut chars = Characteristics::default();
        chars.types = TypeLine::CREATURE.into();
        s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
        // It's able to attack (untapped creature) and required to.
        s.add_continuous_effect(ContinuousEffect::must_attack(id, id, Duration::EndOfTurn));
        assert!(arcana_core::legal_actions::can_attack(&s, s.objects.get(id).unwrap()));
        assert!(s.must_attack(id));

        // An attacker submission that omits it is rejected WITH a reason.
        let reason = illegal_attack_reason(&s, reg, 0, &[]);
        assert!(reason.as_deref().unwrap_or("").contains("must attack"),
            "expected a must-attack reason, got {reason:?}");
        // A creature with no requirement produces no special reason.
        let s2 = GameState::new(2, 0);
        assert_eq!(illegal_attack_reason(&s2, reg, 0, &[]), None);
    }

    /// Covers all three required guarantees of the server logic:
    ///  (1) `/state` returns a `ViewState` (two players, human perspective),
    ///  (2) applying a legal index advances the game across many decisions,
    ///  (3) an out-of-range index is rejected gracefully (Err, not panic).
    #[test]
    fn state_action_flow_and_bad_index() {
        let reg = leaked_catalog();
        let mut core = GameCore::new(reg, 42);

        // (1) /state yields a coherent ViewState from the human's perspective.
        let s = core.snapshot();
        assert!(s.view.game_over.is_none(), "a fresh game is not over");
        assert_eq!(s.view.players.len(), 2, "two players");
        assert_eq!(s.view.perspective, HUMAN, "rendered from the human's seat");
        assert_eq!(s.view.players[HUMAN as usize].life, 20, "starting life");
        assert!(!s.view.legal.is_empty(), "the human faces a real decision");
        assert!(s.view.legal.iter().all(|a| !a.label.is_empty()), "labels are populated");
        // The own hand carries card names (for art lookup); opponent's is hidden.
        assert_eq!(s.view.players[0].hand.len(), s.view.players[0].hand_count);
        assert!(s.view.players[1].hand.is_empty(), "opponent hand stays hidden");

        // (3) Out-of-range indices are rejected gracefully — no panic.
        let len = s.view.legal.len();
        assert_eq!(core.apply_index(len), Err(ApplyError::OutOfRange { index: len, len }));
        assert!(matches!(core.apply_index(usize::MAX), Err(ApplyError::OutOfRange { .. })));

        // (2) Applying legal indices advances the game: drive a bounded run of
        // human decisions, each returning a coherent ViewState. Confirm play
        // actually progressed past the opening (more than one human decision and
        // the turn counter moved forward).
        let opening_turn = s.view.turn;
        let mut cur = s;
        let mut decisions = 0;
        let mut max_turn = opening_turn;
        while cur.view.game_over.is_none() && decisions < 120 {
            decisions += 1;
            // Prefer a real action over Pass/Concede/Mulligan-away so we develop.
            let idx = cur
                .view
                .legal
                .iter()
                .position(|a| {
                    let l = a.label.as_str();
                    l != "Pass" && l != "Concede" && l != "Mulligan (draw a new hand)"
                })
                .unwrap_or(0);
            cur = core.apply_index(idx).expect("a legal index always applies");
            assert_eq!(cur.view.players.len(), 2, "view stays coherent across steps");
            max_turn = max_turn.max(cur.view.turn);
        }
        assert!(decisions > 1, "the human took multiple advancing decisions");
        assert!(max_turn >= opening_turn, "turn counter never regressed");
    }

    /// `apply_index` before any `snapshot` (no decision cached) is a clean Err,
    /// not a panic.
    #[test]
    fn apply_before_any_state_is_graceful() {
        let reg = leaked_catalog();
        let mut core = GameCore::new(reg, 1);
        assert_eq!(core.apply_index(0), Err(ApplyError::NoPendingDecision));
    }

    /// The combat-prompt builder and the matcher agree, and a non-combat legal
    /// list yields no prompt. Pure (no session) so it's deterministic.
    #[test]
    fn combat_prompt_and_matcher_are_consistent() {
        let st = GameState::new(2, 0); // state unused by attacker detection
        // No legal actions / non-combat decisions produce no prompt.
        assert!(combat_prompt(&st, &[]).is_none());

        let mk = || AttackerDeclaration { attacker: 5, defending: DefendingEntity::Player(1) };
        let legal = vec![
            Action::DeclareAttackers { attackers: vec![] }, // the always-legal "no attacks"
            Action::DeclareAttackers { attackers: vec![mk()] },
        ];
        let prompt = combat_prompt(&st, &legal).expect("an attacker prompt");
        assert_eq!(prompt.kind, CombatKind::Attackers);
        assert_eq!(prompt.attackers.len(), 1);
        assert_eq!(prompt.attackers[0].id, 5);
        assert_eq!(prompt.attackers[0].defenders, vec![DefendingEntity::Player(1)]);
        assert!(prompt.blockers.is_empty());

        // The matcher recovers the declaration the prompt advertised, and the
        // empty set (declare no attackers) is always available here.
        use arcana_core::combat::match_attack;
        assert!(match_attack(&legal, &[mk()]).is_some());
        assert!(match_attack(&legal, &[]).is_some());
    }

    /// With eleven creatures able to attack, the legal list holds no attack,
    /// each one alone and all eleven; the host accepted an attack only if it
    /// was listed, so attacking with two was "not legal". A block sent while
    /// attackers are still being declared is refused.
    #[test]
    fn the_host_accepts_an_attack_the_capped_list_lacks() {
        use arcana_core::legal_actions::check_action;
        use arcana_core::combat::{CombatPhase, CombatState};
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::types::{PtValue, TypeLine};
        use arcana_core::zones::Zone;
        let reg = CardRegistry::new();
        let mut s = GameState::new(2, 0);
        s.combat = Some(CombatState { phase: CombatPhase::DeclareAttackers, ..CombatState::new() });
        let able: Vec<ObjectId> = (0..11).map(|_| {
            let id = s.allocate_object_id();
            let mut obj = GameObject::new(id, 0, Zone::Battlefield, 0, Characteristics {
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(2)),
                toughness: Some(PtValue::Fixed(2)),
                ..Default::default()
            });
            obj.status.summoning_sick = false;
            s.objects.insert(obj);
            id
        }).collect();
        let legal = arcana_core::legal_actions::legal_actions(&s, &reg);
        let prompt = combat_prompt(&s, &legal).expect("an attacker prompt");
        assert_eq!(prompt.attackers.len(), 11, "the player is offered all eleven");

        let at = |attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) };
        let two = CombatSubmission::Attackers { attackers: vec![at(able[3]), at(able[8])] };
        assert!(!legal.contains(&Action::DeclareAttackers { attackers: vec![at(able[3]), at(able[8])] }),
            "the list lacks the pair");
        assert_eq!(check_action(&s, &two.into(), &reg), Ok(()));
        let tapped_twice = CombatSubmission::Attackers { attackers: vec![at(able[3]), at(able[3])] };
        assert!(check_action(&s, &tapped_twice.into(), &reg).is_err());
        assert!(check_action(&s, &CombatSubmission::Blockers { blockers: vec![] }.into(), &reg).is_err(),
            "no block while attackers are being declared");
    }

    /// A damage prompt tells the client what each blocker is owed, pumps and
    /// damage already marked included, and a division to start from; a
    /// division made from it is legal whatever its order.
    #[test]
    fn a_damage_prompt_carries_lethal_amounts_and_a_suggestion() {
        use arcana_core::combat::PendingDamagePass;
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::types::{PtValue, TypeLine};
        use arcana_core::zones::Zone;
        let reg = CardRegistry::new();
        let mut s = GameState::new(2, 0);
        let mut put = |s: &mut GameState, owner, power, toughness| {
            let id = s.allocate_object_id();
            let mut obj = GameObject::new(id, owner, Zone::Battlefield, 0, Characteristics {
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(power)),
                toughness: Some(PtValue::Fixed(toughness)),
                ..Default::default()
            });
            obj.status.summoning_sick = false;
            s.objects.insert(obj);
            id
        };
        let (atk, a, b) = (put(&mut s, 0, 6, 6), put(&mut s, 1, 1, 5), put(&mut s, 1, 1, 3));
        s.objects.get_mut(atk).unwrap().characteristics.keywords.push(KeywordAbility::Trample);
        s.objects.get_mut(b).unwrap().damage_marked = 1;
        s.begin_combat();
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1) }]);
        s.apply_declared_blockers([a, b].map(|blocker| BlockerDeclaration { blocker, blocking: atk }).to_vec());
        s.combat.as_mut().unwrap().pending_damage_assignment = Some(PendingDamagePass::Regular);
        let legal = arcana_core::legal_actions::legal_actions(&s, &reg);
        let prompt = combat_prompt(&s, &legal).expect("a prompt");
        assert_eq!(prompt.damage, [DamageGroup {
            attacker: atk, power: 6, trample: true,
            targets: vec![a, b], lethal: vec![5, 2], auto: vec![4, 2],
        }]);
        let may = |distribution| arcana_core::legal_actions::check_action(&s, &CombatSubmission::Damage {
            distributions: vec![DamageAssignment { attacker: atk, distribution }] }.into(), &reg).is_ok();
        assert!(may(vec![(b, 6)]) && may(vec![(b, 5), (a, 1)]) && may(vec![(b, 6), (a, 0)]));
        assert!(!may(vec![(a, 1), (b, 2)]), "nothing tramples past a blocker that lives");
    }

    /// End-to-end combat: play a real game and, whenever a combat prompt is
    /// surfaced, push an actual legal declaration back through the
    /// builder→matcher→apply path. Confirms the server combat wiring drives a
    /// live session, not just a synthetic legal list.
    #[test]
    fn combat_prompt_and_apply_roundtrip_in_a_real_game() {
        let reg = leaked_catalog();
        let mut core = GameCore::new(reg, 11);
        let mut cur = core.snapshot();
        let mut saw_combat = false;
        let mut decisions = 0;

        while cur.view.game_over.is_none() && decisions < 600 {
            decisions += 1;
            if let Some(prompt) = cur.combat.clone() {
                saw_combat = true;
                // Replay an actual enumerated declaration through the public
                // submission path (the field is in-module-visible to the test).
                let sub = match prompt.kind {
                    CombatKind::Attackers => {
                        let attackers = core
                            .legal
                            .iter()
                            .find_map(|a| match a {
                                Action::DeclareAttackers { attackers } => Some(attackers.clone()),
                                _ => None,
                            })
                            .expect("a DeclareAttackers is enumerated for an attacker prompt");
                        CombatSubmission::Attackers { attackers }
                    }
                    CombatKind::Blockers => {
                        let blockers = core
                            .legal
                            .iter()
                            .find_map(|a| match a {
                                Action::DeclareBlockers { blockers } => Some(blockers.clone()),
                                _ => None,
                            })
                            .expect("a DeclareBlockers is enumerated for a blocker prompt");
                        CombatSubmission::Blockers { blockers }
                    }
                    CombatKind::AssignDamage => {
                        let distributions = core
                            .legal
                            .iter()
                            .find_map(|a| match a {
                                Action::AssignCombatDamage { distributions } =>
                                    Some(distributions.clone()),
                                _ => None,
                            })
                            .expect("an AssignCombatDamage is enumerated for a damage prompt");
                        CombatSubmission::Damage { distributions }
                    }
                };
                cur = core.apply_combat(sub).expect("a real legal declaration applies");
                continue;
            }
            // Non-combat: greedily take a developing action so we reach combat.
            let idx = cur
                .view
                .legal
                .iter()
                .position(|a| {
                    let l = a.label.as_str();
                    l != "Pass" && l != "Concede" && l != "Mulligan (draw a new hand)"
                })
                .unwrap_or(0);
            cur = core.apply_index(idx).expect("a legal index applies");
        }

        assert!(saw_combat, "expected at least one combat declaration in a full game");
    }

    /// Auto-tap: drive to the first state with a playable hand card, click it,
    /// and confirm it leaves the hand (a land played / spell cast). Also confirms
    /// a non-playable card is rejected gracefully.
    #[test]
    fn auto_tap_plays_a_playable_card() {
        let reg = leaked_catalog();
        let mut core = GameCore::new(reg, 11);

        // At the opening (mulligan), nothing is playable → auto-tap is rejected.
        let s = core.snapshot();
        let some_card = s.view.players[0].hand[0].id;
        assert!(matches!(core.auto_tap_and_cast(some_card),
            Err(ApplyError::NotPlayable { .. })),
            "can't auto-tap during the mulligan");

        // Advance (keeping the hand, taking real actions) until a hand card is
        // flagged playable — on turn one that's a land.
        let mut cur = s;
        let mut guard = 0;
        loop {
            guard += 1;
            assert!(guard < 300, "should reach a playable card");
            assert!(cur.view.game_over.is_none(), "game ended before a playable card");
            // Turn one: the first playable card is a land. Auto-tap it and
            // confirm it entered the human's battlefield. (Battlefield is a clean
            // signal — the bot's interleaved turn never adds to the human's side,
            // whereas hand_count is confounded by the human's next-turn draw.)
            if let Some(card) = cur.view.players[0].hand.iter().find(|c| c.playable && c.is_land) {
                let id = card.id;
                let before_bf = cur.view.players[0].battlefield.len();
                let after = core.auto_tap_and_cast(id).expect("a playable land plays");
                assert!(after.view.players[0].battlefield.len() > before_bf,
                    "the auto-tapped land entered the battlefield");
                return;
            }
            let idx = cur.view.legal.iter().position(|a| {
                let l = a.label.as_str();
                l != "Pass" && l != "Concede" && l != "Mulligan (draw a new hand)"
            }).unwrap_or(0);
            cur = core.apply_index(idx).expect("legal index applies");
        }
    }

    /// London-mulligan bottoming: after one mulligan + keep the human is asked to
    /// bottom one card (their choice), and the choice is validated.
    #[test]
    fn mulligan_bottoming_surfaced_and_validated() {
        let reg = leaked_catalog();
        let mut core = GameCore::new(reg, 5);
        let s = core.snapshot();
        // Mulligan once.
        let again = s.view.legal.iter()
            .position(|a| a.label == "Mulligan (draw a new hand)").expect("can mulligan");
        let s = core.apply_index(again).expect("mulligan applies");

        // The human must now choose ONE card to bottom — not auto-resolved —
        // before deciding on the new hand.
        assert_eq!(s.bottom, Some(1), "one mulligan => bottom 1, surfaced to the human");
        assert_eq!(s.view.players[0].hand.len(), 7, "the full new hand is shown to choose from");

        // Malformed submissions are rejected, not panicked.
        assert!(matches!(core.bottom_cards(vec![]), Err(ApplyError::IllegalBottom { owed: 1 })));
        assert!(matches!(core.bottom_cards(vec![u32::MAX]), Err(ApplyError::IllegalBottom { .. })));

        // A valid choice (any one hand card) applies and clears the bottoming.
        let card = s.view.players[0].hand[0].id;
        let after = core.bottom_cards(vec![card]).expect("valid bottom applies");
        assert_eq!(after.bottom, None, "bottoming resolved");
        // Then the six cards are kept or not.
        assert_eq!(after.view.players[0].hand.len(), 6);
        let keep = after.view.legal.iter()
            .position(|a| a.label == "Keep this hand").expect("can keep");
        assert!(after.view.legal.iter().any(|a| a.label == "Mulligan (draw a new hand)"));
        let begun = core.apply_index(keep).expect("keep applies");
        assert_eq!(begun.view.players[0].hand_count, 6);
    }

    /// In a match between two people the other player learns who declared a
    /// mulligan and how many cards went to the bottom, and never which
    /// (CR 103.5, 402.3). The first deck holds no card of the second, so a
    /// name of it anywhere in what the second player is sent is a leak.
    #[test]
    fn the_other_player_sees_that_a_mulligan_was_taken_and_not_the_cards() {
        let reg = leaked_catalog();
        let names = ["Forest", "Grizzly Bears", "Giant Growth", "Llanowar Elves", "Shivan Dragon",
            "Serra Angel", "Lightning Bolt", "Counterspell", "Dark Ritual", "Swords to Plowshares"];
        let id = |n: &str| reg.card_id_by_name(n).unwrap_or_else(|| panic!("{n} is registered"));
        let decks = vec![names.iter().flat_map(|n| vec![id(n); 4]).collect(), vec![id("Island"); 40]];
        let mut core = bare_core(reg, Session::new(decks, reg, vec![Seat::Human, Seat::Human], 7));
        let index = |s: &StateResponse, label: &str| s.view.legal.iter()
            .position(|a| a.label == label).unwrap_or_else(|| panic!("{label} is offered"));
        // What the second player is sent, checked for the first one's cards.
        let told = |core: &mut GameCore| {
            let s = core.snapshot_for(1);
            let sent = serde_json::to_string(&s).unwrap();
            for n in names { assert!(!sent.contains(n), "{n} is in what the other player is sent"); }
            assert!(s.view.players[0].hand.is_empty() && s.bottom.is_none());
            s
        };
        // The lines about the opening hand, each told once.
        let said = |s: &StateResponse| -> Vec<String> {
            s.events.iter().filter(|l| !l.contains(" draw") && !l.contains(" shuffle")).cloned().collect()
        };

        let s = core.snapshot_for(0);
        let dealt: Vec<ObjectId> = s.view.players[0].hand.iter().map(|c| c.id).collect();
        let s = core.apply_index_for(0, index(&s, "Mulligan (draw a new hand)")).unwrap();
        let held: Vec<ObjectId> = s.view.players[0].hand.iter().map(|c| c.id).collect();
        assert_eq!(held, dealt, "the hand stays until the other player has declared");
        // The second player is asked knowing what the first declared.
        let s = told(&mut core);
        assert_eq!(said(&s), ["Opponent takes a mulligan"]);
        assert_eq!((s.view.players[0].hand_count, s.view.players[0].library_count), (7, 33));
        core.apply_index_for(1, index(&s, "Keep this hand")).unwrap();

        // Now the first player has seven new cards, and picks one to put back.
        let s = core.snapshot_for(0);
        assert_eq!((s.bottom, s.view.players[0].hand.len()), (Some(1), 7));
        assert_eq!(said(&s), ["Opponent keeps their hand"]);
        assert!(s.view.players[0].hand.iter().all(|c| !dealt.contains(&c.id)));
        let s1 = told(&mut core);
        assert_eq!((s1.view.players[0].hand_count, said(&s1)), (7, vec![]), "told once, and not of their own keep");
        assert!(matches!(core.bottom_cards_for(1, vec![s.view.players[0].hand[2].id]),
            Err(ApplyError::NotYourTurn { .. })), "the other player can't choose for them");
        core.bottom_cards_for(0, vec![s.view.players[0].hand[2].id]).unwrap();
        let s = told(&mut core);
        assert_eq!(said(&s), ["Opponent puts 1 card on the bottom of their library"]);
        assert_eq!((s.view.players[0].hand_count, s.view.players[0].library_count), (6, 34));
        // The next round asks the first player alone.
        assert_eq!(core.awaiting_seat(), Some(0));
        assert!(s.view.legal.is_empty());
        let s = core.snapshot_for(0);
        core.apply_index_for(0, index(&s, "Keep this hand")).unwrap();
        assert_eq!(said(&told(&mut core)), ["Opponent keeps their hand"]);
    }

    /// A game started with a custom deck actually plays that deck: the human's
    /// zones account for exactly the deck's cards.
    #[test]
    fn new_with_deck_uses_the_given_deck() {
        let reg = leaked_catalog();
        let deck = arcana_ai::deckeval::sample_deck(reg, 3);
        let mut core = GameCore::new_with_deck(reg, 1, deck.clone());
        let s = core.snapshot();
        let p0 = &s.view.players[0];
        assert_eq!(p0.library_count + p0.hand_count, deck.len(),
            "the human's library + hand equal the custom deck size");
        assert!(s.view.game_over.is_none());
        assert!(!s.view.legal.is_empty());
    }

    /// Each seat plays its own deck: the human's and opponent's zones each
    /// account for their distinct deck's cards.
    #[test]
    fn new_with_decks_gives_each_seat_its_deck() {
        let reg = leaked_catalog();
        let human = arcana_ai::deckeval::sample_deck(reg, 3);
        let mut opponent = arcana_ai::deckeval::sample_deck(reg, 9);
        opponent.truncate(opponent.len().saturating_sub(5)); // make the decks differ in size
        assert_ne!(human.len(), opponent.len(), "decks should differ for the test");

        let mut core = GameCore::new_with_decks(reg, 1, human.clone(), opponent.clone());
        let s = core.snapshot();
        let p0 = &s.view.players[0];
        let p1 = &s.view.players[1];
        assert_eq!(p0.library_count + p0.hand_count, human.len(), "seat 0 plays the human deck");
        assert_eq!(p1.library_count + p1.hand_count, opponent.len(), "seat 1 plays the opponent deck");
    }

    /// A MatchConfig builds a duel: seat 0 (local human) plays its deck, seat 1
    /// (a bot rival) plays its own. Bad configs return Err, not panic.
    #[test]
    fn from_match_config_builds_a_duel_and_rejects_bad_input() {
        let reg = leaked_catalog();
        let human = arcana_ai::deckeval::sample_deck(reg, 3);
        let opp = arcana_ai::deckeval::sample_deck(reg, 9);
        let local = |deck: Vec<CardId>| SeatSpec::Local {
            profile: PlayerProfile { name: "Levi".into() },
            deck, identity: DeckIdentity::default(),
        };
        let cfg = MatchConfig {
            seats: vec![
                local(human.clone()),
                SeatSpec::Bot {
                    profile: PlayerProfile { name: "The Pyromancer".into() },
                    agenda: "Burn it all.".into(),
                    deck: opp.clone(),
                    identity: DeckIdentity::default(),
                    difficulty: Difficulty::Hard,
                },
            ],
            first_player: FirstPlayer::Random,
            seed: 7,
        };
        let mut core = GameCore::from_match_config(reg, &cfg).expect("valid duel");
        let s = core.snapshot();
        assert_eq!(s.view.players[0].library_count + s.view.players[0].hand_count,
            human.len(), "seat 0 plays the human deck");
        assert!(s.view.game_over.is_none());

        // One seat → error.
        let one = MatchConfig { seats: vec![local(human.clone())], ..Default::default() };
        assert!(GameCore::from_match_config(reg, &one).is_err());
        // Network opponent → not yet supported.
        let net = MatchConfig {
            seats: vec![local(human.clone()),
                SeatSpec::Network { profile: PlayerProfile::default(),
                    identity: DeckIdentity::default() }],
            ..Default::default()
        };
        assert!(GameCore::from_match_config(reg, &net).is_err());

        // W-1 regression: an unregistered card id must be a 400-able Err, not a
        // worker-killing panic downstream in the engine.
        let mut poisoned = human.clone();
        poisoned[3] = u32::MAX;
        let bad = MatchConfig {
            seats: vec![local(poisoned),
                SeatSpec::Bot { profile: PlayerProfile::default(), agenda: String::new(),
                    deck: opp.clone(), identity: DeckIdentity::default(),
                    difficulty: Difficulty::Normal }],
            ..Default::default()
        };
        let err = GameCore::from_match_config(reg, &bad).err().unwrap();
        assert!(err.contains("unknown card id"), "got: {err}");

        // And the bot seat is validated too, including the size cap.
        let huge = MatchConfig {
            seats: vec![local(human.clone()),
                SeatSpec::Bot { profile: PlayerProfile::default(), agenda: String::new(),
                    deck: vec![opp[0]; MAX_DECK_SIZE + 1], identity: DeckIdentity::default(),
                    difficulty: Difficulty::Normal }],
            ..Default::default()
        };
        let err = GameCore::from_match_config(reg, &huge).err().unwrap();
        assert!(err.contains("at most"), "got: {err}");
    }

    /// Overhaul step 2 wiring: the /pass-until core path arms the one-shot
    /// directive and advances to the stop in a single call. (Stop-point
    /// semantics are pinned in arcana-ai's session tests; this covers the
    /// GameCore/route plumbing.)
    #[test]
    fn pass_until_advances_to_a_later_window() {
        use arcana_ai::session::PassUntil;
        let reg = leaked_catalog();
        let mut core = GameCore::new(reg, 42);
        let s = core.snapshot();
        let keep = s.view.legal.iter()
            .position(|a| a.label != "Mulligan (draw a new hand)" && a.label != "Concede")
            .expect("a keep option");
        let s = core.apply_index(keep).expect("keep the opening hand");
        let turn0 = s.view.turn;
        let s = core.pass_until(PassUntil::MyNextTurn);
        assert!(s.view.game_over.is_some() || s.view.turn > turn0,
            "skip-to-my-next-turn must advance the turn counter ({} -> {})",
            turn0, s.view.turn);
    }

    /// W-7 regression: `FirstPlayer::Random` is a real coin flip — across a
    /// spread of seeds BOTH seats get the play (it used to be seat 0 always).
    #[test]
    fn random_first_player_gives_both_seats_the_play() {
        let reg = leaked_catalog();
        let human = arcana_ai::deckeval::sample_deck(reg, 3);
        let mut saw = [false; 2];
        for seed in 1..=32u64 {
            let cfg = MatchConfig {
                seats: vec![
                    SeatSpec::Local { profile: PlayerProfile::default(),
                        deck: human.clone(), identity: DeckIdentity::default() },
                    SeatSpec::Bot { profile: PlayerProfile::default(),
                        agenda: String::new(), deck: human.clone(),
                        identity: DeckIdentity::default(),
                        difficulty: Difficulty::Easy },
                ],
                first_player: FirstPlayer::Random,
                seed,
            };
            let core = GameCore::from_match_config(reg, &cfg).expect("valid duel");
            saw[core.session.state().turn.active_player as usize] = true;
            if saw[0] && saw[1] { break; }
        }
        assert!(saw[0] && saw[1],
            "32 random seeds never gave one of the seats the play: {saw:?}");
    }

    /// W-3 regression: a panic inside a game-thread command becomes an error
    /// reply (with the panic text), not a dead thread.
    #[test]
    fn contain_turns_panics_into_errors() {
        let ok: Result<u32, String> = contain("test", || Ok(7));
        assert_eq!(ok, Ok(7));
        let err: Result<u32, String> = contain("test", || panic!("invariant violated"));
        let msg = err.err().unwrap();
        assert!(msg.contains("invariant violated"), "got: {msg}");
        let err: Result<u32, String> =
            contain("test", || panic!("{} exploded", "formatted"));
        assert!(err.err().unwrap().contains("formatted exploded"));
    }

    /// Two people with decks of free instants whose effect panics.
    fn trapped_core() -> GameCore {
        use arcana_core::registry::{CardDefinition, SpellAbilityDef};
        fn trap(_: &GameState, _: &arcana_core::stack::StackEntry, _: &CardRegistry) -> Vec<arcana_core::effects::Effect> {
            panic!("the trap went off")
        }
        let mut reg = CardRegistry::new();
        let name = reg.interner_mut().intern("Trap");
        let card = reg.register(CardDefinition::new(name, arcana_core::objects::Characteristics {
            name,
            types: arcana_core::types::TypeLine(arcana_core::types::TypeLine::INSTANT),
            mana_cost: Some(arcana_core::mana::ManaCost::parse("{0}").unwrap()),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Panic.".into(), target_requirements: Vec::new(), modal: None, effect: trap,
        }));
        let reg: &'static CardRegistry = Box::leak(Box::new(reg));
        let session = Session::new(vec![vec![card; 40]; 2], reg, vec![Seat::Human, Seat::Human], 7);
        bare_core(reg, session)
    }

    /// What `contain`'s promise rests on: after a contained panic in the
    /// player's own action the game is where it was, the transcript does not
    /// hold the action, and the same request can be answered again. An
    /// action the engine refuses leaves the game alone in the same way, and
    /// the player is told why.
    #[test]
    fn a_failed_action_leaves_the_game_as_it_was() {
        let mut core = trapped_core();
        let answer = |core: &mut GameCore, wanted: fn(&Action) -> bool| {
            core.snapshot_for(0);
            let seat = core.awaiting_seat().expect("someone is to act");
            let i = core.legal.iter().position(wanted).expect("it is offered");
            contain("test", || core.apply_index_for(seat, i).map(|_| ()).map_err(|e| e.to_string()))
        };
        for _ in 0..2 { answer(&mut core, |a| matches!(a, Action::MulliganKeep)).unwrap(); }
        // The caster passes on their own spell by themselves (auto-pass).
        answer(&mut core, |a| matches!(a, Action::CastSpell { .. })).unwrap();

        let same = |core: &mut GameCore, doing: fn(&mut GameCore, PlayerId) -> String| {
            core.snapshot_for(0);
            let seat = core.awaiting_seat().expect("someone is to act");
            let (choices, legal) = (core.snapshot_for(seat).view.legal.len(), core.legal.clone());
            let recorded = core.record().actions.len();
            let objects = core.session.state().objects.iter().count();
            let said = doing(core, seat);
            assert_eq!(core.record().actions.len(), recorded, "nothing was recorded");
            assert_eq!(core.legal, legal, "the decision is still the cached one");
            assert_eq!(core.session.state().objects.iter().count(), objects, "the game is still there");
            assert_eq!(core.snapshot_for(seat).view.legal.len(), choices, "with the same choices");
            said
        };
        // An action no list holds, reached the way a real one is: by its
        // index in the cached list. No choice is pending.
        let said = same(&mut core, |core, seat| {
            core.legal.push(Action::SubmitResolutionChoice {
                id: 0, response: arcana_core::actions::ChoiceResponse::PayOrDecline { pay: true },
            });
            let bad = core.legal.len() - 1;
            let reply = core.apply_index_for(seat, bad).map(|_| ()).map_err(|e| e.to_string());
            core.legal.pop();
            reply.unwrap_err()
        });
        assert_eq!(said, "that move is not legal: nothing asks for this now");
        // The other player's pass lets the trap resolve.
        let said = same(&mut core, |core, seat| {
            let pass = core.legal.iter().position(|a| a.is_pass()).unwrap();
            contain("test", || core.apply_index_for(seat, pass).map(|_| ()).map_err(|e| e.to_string())).unwrap_err()
        });
        assert!(said.contains("internal engine error"), "got: {said}");
        // And the game goes on: another trap is cast in answer.
        let recorded = core.record().actions.len();
        answer(&mut core, |a| matches!(a, Action::CastSpell { .. })).unwrap();
        assert!(matches!(core.record().actions[recorded..], [Action::CastSpell { .. }, ..]));
    }

    /// A bot that plays at random until `armed`, then panics when asked.
    struct Tripwire {
        inner: arcana_ai::search::RandomStatePolicy,
        armed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }
    impl arcana_ai::search::StatePolicy for Tripwire {
        fn choose(&mut self, state: &GameState, registry: &CardRegistry,
                  decider: PlayerId, legal: &[Action]) -> Action {
            if self.armed.load(std::sync::atomic::Ordering::SeqCst) {
                panic!("the bot's search tripped");
            }
            self.inner.choose(state, registry, decider, legal)
        }
    }

    /// The other way a request can panic: the player's action is applied and
    /// the bot's reply panics after it. The position has moved, so the list
    /// cached for the old one must not answer a repeated request.
    #[test]
    fn a_contained_panic_in_the_bots_reply_leaves_no_stale_decision() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let reg = leaked_catalog();
        let armed = std::sync::Arc::new(AtomicBool::new(false));
        let deck = arcana_ai::deckeval::sample_deck(reg, DECK_SEED);
        let seats = vec![Seat::Human, Seat::Bot(Box::new(Tripwire {
            inner: arcana_ai::search::RandomStatePolicy::new(3), armed: armed.clone(),
        }))];
        let session = Session::new(vec![deck.clone(), deck], reg, seats, 7);
        let mut core = bare_core(reg, session);
        core.snapshot_for(HUMAN);
        assert_eq!(core.awaiting_seat(), Some(HUMAN));

        // Pass (or take the first choice) until an action hands the bot a
        // decision; armed, the bot panics there.
        armed.store(true, Ordering::SeqCst);
        let mut tripped = None;
        for _ in 0..200 {
            let recorded = core.record().actions.len();
            let pick = core.legal.iter().position(|a| a.is_pass()).unwrap_or(0);
            let reply = contain("test", || core.apply_index_for(HUMAN, pick).map_err(|e| format!("{e:?}")));
            if let Err(msg) = reply {
                assert!(msg.contains("the bot's search tripped"), "got: {msg}");
                tripped = Some(recorded);
                break;
            }
        }
        let recorded = tripped.expect("the bot was asked within 200 of the player's actions");

        assert_eq!(core.record().actions.len(), recorded + 1,
            "the player's action was applied before the bot was asked");
        assert!(core.legal.is_empty() && core.awaiting.is_none(),
            "no decision is cached for a position the game has left");
        assert_eq!(core.apply_index_for(HUMAN, 0).err(), Some(ApplyError::NoPendingDecision),
            "a repeated request is refused, not applied to the new position");
        assert_eq!(core.record().actions.len(), recorded + 1);

        // With the bot answering again the game goes on from where it is.
        armed.store(false, Ordering::SeqCst);
        let resumed = core.snapshot_for(HUMAN);
        assert!(resumed.view.game_over.is_some() || core.awaiting_seat() == Some(HUMAN));
        assert!(core.record().actions.len() > recorded + 1, "the bot has played");
    }

    /// `pass_until_for` advances the session past the cached decision without
    /// going through `apply_to_session`. If a subsequent step or the bot's
    /// reply panics, the cached decision must not linger for the old position.
    #[test]
    fn a_contained_panic_during_pass_until_leaves_no_stale_decision() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use arcana_ai::session::PassUntil;
        let reg = leaked_catalog();
        let armed = std::sync::Arc::new(AtomicBool::new(false));
        let deck = arcana_ai::deckeval::sample_deck(reg, DECK_SEED);
        let seats = vec![Seat::Human, Seat::Bot(Box::new(Tripwire {
            inner: arcana_ai::search::RandomStatePolicy::new(3), armed: armed.clone(),
        }))];
        let session = Session::new(vec![deck.clone(), deck], reg, seats, 7);
        let mut core = bare_core(reg, session);
        core.snapshot_for(HUMAN);
        assert_eq!(core.awaiting_seat(), Some(HUMAN));

        // Keep the opening hand so we reach a priority window where
        // `pass_until` passes for the human and advances into the bot's turn.
        let keep = core.legal.iter()
            .position(|a| matches!(a, Action::MulliganKeep))
            .expect("opening hand offers MulliganKeep");
        core.apply_index_for(HUMAN, keep).expect("keep opening hand");
        assert_eq!(core.awaiting_seat(), Some(HUMAN));
        assert!(core.legal.iter().any(|a| a.is_pass()), "at a priority window");

        let recorded = core.record().actions.len();
        armed.store(true, Ordering::SeqCst);
        let reply = contain("test", || Ok(core.pass_until_for(HUMAN, PassUntil::MyNextTurn)));
        let msg = reply.err().expect("the bot panicked during pass_until");
        assert!(msg.contains("the bot's search tripped"), "got: {msg}");

        assert!(core.record().actions.len() > recorded,
            "pass_until advanced the session before the bot panicked");
        assert!(core.legal.is_empty() && core.awaiting.is_none(),
            "no decision is cached for a position pass_until has left");
        let after_panic = core.record().actions.len();
        assert_eq!(core.apply_index_for(HUMAN, 0).err(), Some(ApplyError::NoPendingDecision),
            "a repeated request is refused, not applied to the new position");
        assert_eq!(core.record().actions.len(), after_panic);

        armed.store(false, Ordering::SeqCst);
        let resumed = core.snapshot_for(HUMAN);
        assert!(resumed.view.game_over.is_some() || core.awaiting_seat() == Some(HUMAN));
    }

    /// A new game whose bot is on the play and panics in its opening is
    /// refused with the error, and the game on the table stays. One that
    /// opens cleanly replaces it.
    #[test]
    fn a_new_game_that_panics_in_its_first_snapshot_does_not_replace_the_table() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let reg = leaked_catalog();
        let mut table = two_human_core(reg, 7);
        table.snapshot_for(0);
        let seat = table.awaiting_seat().expect("someone is to act");
        table.apply_index_for(seat, 0).expect("one action in");
        let recorded = table.record().actions.len();
        assert!(recorded > 0);

        let with_bot_first = |armed: &std::sync::Arc<AtomicBool>| {
            let deck = arcana_ai::deckeval::sample_deck(reg, DECK_SEED);
            let seats = vec![Seat::Human, Seat::Bot(Box::new(Tripwire {
                inner: arcana_ai::search::RandomStatePolicy::new(3), armed: armed.clone(),
            }))];
            bare_core(reg, Session::new_first_player(vec![deck.clone(), deck], reg, seats, 11, 1))
        };

        let armed = std::sync::Arc::new(AtomicBool::new(true));
        let mut prepared = false;
        let reply = deal(&mut table, with_bot_first(&armed), "test", |_| prepared = true);
        let msg = reply.err().expect("the bot's opening panicked and was contained");
        assert!(msg.contains("the bot's search tripped"), "got: {msg}");
        assert!(prepared, "the new game was prepared before its first snapshot");
        assert_eq!(table.record().actions.len(), recorded, "the game on the table is the old one");
        assert_eq!(table.record().seed, 7);

        armed.store(false, Ordering::SeqCst);
        let first = deal(&mut table, with_bot_first(&armed), "test", |_| ()).expect("a clean opening");
        assert_eq!(table.record().seed, 11, "the new game is on the table");
        assert!(first.view.game_over.is_some() || table.awaiting_seat() == Some(HUMAN));
    }

    /// The Stage's wire contract: a MatchConfig (with the `#[serde(tag="kind")]`
    /// seats) round-trips through JSON, so the frontend can post exactly this.
    #[test]
    fn match_config_json_roundtrips() {
        let cfg = MatchConfig {
            seats: vec![
                SeatSpec::Local { profile: PlayerProfile { name: "Levi".into() },
                    deck: vec![1, 2, 3], identity: DeckIdentity::default() },
                SeatSpec::Bot { profile: PlayerProfile { name: "Rival".into() },
                    agenda: "x".into(), deck: vec![4, 5],
                    identity: DeckIdentity::default(), difficulty: Difficulty::Easy },
            ],
            first_player: FirstPlayer::Seat { index: 0 },
            seed: 42,
        };
        let json = serde_json::to_string(&cfg).expect("serialize");
        assert!(json.contains("\"kind\":\"Local\"") && json.contains("\"kind\":\"Bot\""));
        let back: MatchConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.seats.len(), 2);
        assert!(matches!(back.seats[0], SeatSpec::Local { .. }));
        assert!(matches!(back.first_player, FirstPlayer::Seat { index: 0 }));
    }

    #[test]
    fn color_combo_names_are_factions() {
        assert_eq!(color_combo_name(ColorSet::red()), "Mono-Red");
        assert_eq!(color_combo_name(ColorSet::white() | ColorSet::red()), "Boros");
        assert_eq!(color_combo_name(
            ColorSet::white() | ColorSet::blue() | ColorSet::black()), "Esper");
        assert_eq!(color_combo_name(
            ColorSet::white() | ColorSet::black() | ColorSet::red()), "Mardu");
        assert_eq!(color_combo_name(ColorSet::default()), "Colorless");
        let five = ColorSet::white() | ColorSet::blue() | ColorSet::black()
            | ColorSet::red() | ColorSet::green();
        assert_eq!(color_combo_name(five), "Five-Color");
    }

    #[test]
    fn derive_deck_identity_from_sample_deck() {
        let reg = leaked_catalog();
        let deck = arcana_ai::deckeval::sample_deck(reg, 3);
        assert!(!deck.is_empty());
        let id = derive_deck_identity(reg, &deck, None);
        assert_ne!(id.colors.0, 0, "a sample deck has colored cards");
        assert!(id.portrait.is_some(), "a deck has a signature non-land card");
        assert!(!id.name.trim().is_empty(), "a default faction name is produced");
        assert!(["aggro", "midrange", "control"].contains(&id.archetype.as_str()),
            "archetype is one of the three: {}", id.archetype);
        // A supplied (saved) name overrides the derived default.
        let named = derive_deck_identity(reg, &deck, Some("My Brew".into()));
        assert_eq!(named.name, "My Brew");
    }

    #[test]
    fn personalities_roster_is_well_formed() {
        let reg = leaked_catalog();
        let roster = personalities(reg);
        assert!(roster.len() >= 5, "a few named rivals exist");
        let mut ids = std::collections::HashSet::new();
        for p in &roster {
            assert!(ids.insert(p.id.clone()), "rival ids are unique: {}", p.id);
            assert!(!p.profile.name.trim().is_empty(), "{} has a name", p.id);
            assert!(!p.agenda.trim().is_empty(), "{} has an agenda", p.id);
            assert!(!p.deck.is_empty(), "{} has a deck", p.id);
            assert_ne!(p.identity.colors.0, 0, "{} has a colored identity", p.id);
            assert!(p.identity.portrait.is_some(), "{} has a signature card", p.id);
        }
        // Each rival's deck builds a valid duel as the opponent seat.
        let human = arcana_ai::deckeval::sample_deck(reg, 3);
        let p = &roster[0];
        let cfg = MatchConfig {
            seats: vec![
                SeatSpec::Local { profile: PlayerProfile::default(),
                    deck: human.clone(), identity: DeckIdentity::default() },
                SeatSpec::Bot { profile: p.profile.clone(), agenda: p.agenda.clone(),
                    deck: p.deck.clone(), identity: p.identity.clone(),
                    difficulty: p.difficulty },
            ],
            ..Default::default()
        };
        assert!(GameCore::from_match_config(reg, &cfg).is_ok(),
            "a roster rival is a valid opponent seat");
    }

    /// The catalog query layer works over the real ~20k-card catalog: an
    /// unconstrained query sees every card, and filters genuinely narrow it.
    #[test]
    fn catalog_query_over_real_catalog() {
        use arcana_core::catalog::{query, CardQuery};
        let reg = leaked_catalog();
        let all = query(reg, &CardQuery::default());
        assert_eq!(all.len(), reg.len(), "unconstrained query returns the whole catalog");
        assert!(all.len() > 1000, "the real catalog is large");
        assert!(all.iter().all(|c| !c.name.is_empty() && !c.type_line.is_empty()));

        let creatures = query(reg, &CardQuery {
            types: Some(vec!["creature".into()]), ..Default::default() });
        assert!(!creatures.is_empty() && creatures.len() < all.len());
        assert!(creatures.iter().all(|c| c.is_creature));

        let cheap_red = query(reg, &CardQuery {
            colors: Some(vec!['R']), cmc_max: Some(2), ..Default::default() });
        assert!(cheap_red.iter().all(|c| c.colors.contains(&'R') && c.mana_value <= 2));

        let capped = query(reg, &CardQuery { limit: Some(25), ..Default::default() });
        assert_eq!(capped.len(), 25);
    }

    /// The StateResponse round-trips through JSON — the actual web transport.
    #[test]
    fn state_response_serializes() {
        let reg = leaked_catalog();
        let mut core = GameCore::new(reg, 3);
        let s = core.snapshot();
        let json = serde_json::to_string(&s).expect("serialize StateResponse");
        let back: StateResponse = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, s);
    }

    /// What the table is drawn from, over one spell: a land to tap is not
    /// something to use, the spell is on the stack under its caster's name, and
    /// its scry shows the player the card, and nobody else.
    #[test]
    fn the_table_shows_the_stack_and_what_a_scry_looks_at() {
        let reg = leaked_catalog();
        let named = |n: &str| (1..).find(|&id| {
            let def = reg.get(id).expect("the card is in the catalog");
            reg.interner().resolve(def.name) == Some(n)
        }).unwrap();
        let deck: DeckList = [vec![named("Opt"); 20], vec![named("Island"); 20]].concat();
        let mut core = GameCore::new_with_decks(reg, 5, deck.clone(), deck);
        // Your own spell resolves without a stop unless you keep full control.
        core.set_auto_pass(arcana_ai::session::AutoPass::FullControl);
        let mut cur = core.snapshot();
        for _ in 0..200 {
            if cur.table.stack.first().is_some_and(|s| s.look.by == 0) { break; }
            cur = match cur.view.players[0].hand.iter().find(|c| c.playable) {
                Some(c) => { let id = c.id; core.auto_tap_and_cast(id) }
                None => core.apply_index(0),
            }.expect("an offered move applies");
            for c in &cur.view.players[0].battlefield {
                assert!(!c.activatable, "an Island only makes mana");
                assert!(c.tapped || !cur.view.legal.iter().any(|a| a.source == Some(c.id) && !a.mana));
            }
        }
        let spell = &cur.table.stack[0];
        assert_eq!((spell.look.by, spell.look.spell, spell.card.name.as_str()), (0, true, "Opt"));
        assert!(cur.looking.is_empty());

        while cur.looking.is_empty() {
            assert!(!cur.table.stack.is_empty(), "the scry asks before the spell is done");
            let pass = cur.view.legal.iter().position(|a| a.label.starts_with("Pass")).unwrap();
            cur = core.apply_index(pass).unwrap();
        }
        let card = cur.looking[0].name.clone();
        assert!(card == "Opt" || card == "Island", "{card}");
        for a in cur.view.legal.iter().filter(|a| a.label != "Concede") {
            assert!(a.label.contains(&card), "{}", a.label);
        }
        assert!(core.snapshot_for(1).looking.is_empty());
    }

    /// A target is chosen before any mana is made, even when there is only
    /// one: selecting Duress (its one target, the opponent) taps nothing and
    /// answers with the way to cast it, and that way's plan casts it.
    #[test]
    fn a_spell_with_one_target_asks_for_it_before_tapping() {
        let reg = leaked_catalog();
        let named = |n: &str| (1..).find(|&id| {
            let def = reg.get(id).expect("the card is in the catalog");
            reg.interner().resolve(def.name) == Some(n)
        }).unwrap();
        let deck: DeckList = [vec![named("Duress"); 20], vec![named("Swamp"); 20]].concat();
        let mut core = GameCore::new_with_decks(reg, 5, deck.clone(), deck);
        core.set_auto_pass(arcana_ai::session::AutoPass::FullControl);
        let mut cur = core.snapshot();
        for _ in 0..300 {
            let me = &cur.view.players[0];
            if me.hand.iter().any(|c| c.playable && c.name == "Duress") && cur.table.stack.is_empty() { break; }
            cur = match me.hand.iter().find(|c| c.playable && c.is_land) {
                Some(c) => { let id = c.id; core.auto_tap_and_cast(id) }
                None => core.apply_index(cur.view.legal.iter().position(|a| a.label.starts_with("Pass") || a.label.starts_with("Keep")).unwrap_or(0)),
            }.expect("an offered move applies");
        }
        let duress = cur.view.players[0].hand.iter().find(|c| c.playable && c.name == "Duress").expect("Duress is castable").id;
        let swamps: Vec<ObjectId> = cur.view.players[0].battlefield.iter().filter(|c| c.is_land).map(|c| c.id).collect();
        assert!(matches!(core.ways_to_cast_paying(0, duress, &keeping(&swamps)), Err(ApplyError::NotPlayable { .. })),
            "with every land kept, nothing pays for Duress");
        let asked = core.auto_tap_and_cast(duress).expect("Duress is playable");
        let me = &asked.view.players[0];
        assert!(me.hand.iter().any(|c| c.id == duress), "Duress is still in hand");
        assert_eq!(me.mana_pool, 0, "no mana was made");
        assert!(me.battlefield.iter().all(|c| !c.tapped), "no land was tapped");
        assert_eq!(asked.ways.len(), 1, "one way to cast it: {:?}", asked.ways);
        let way = &asked.ways[0];
        assert_eq!(way.view.targets, vec![TargetRef { object: None, player: Some(1) }]);
        assert!(matches!(way.plan.last(), Some(Action::CastSpell { object_id, .. }) if *object_id == duress));
        let cast = core.apply_plan(&way.plan).expect("the way's plan applies");
        assert!(cast.view.players[0].hand.iter().all(|c| c.id != duress), "Duress was cast");
    }

    /// A spell with X in its cost is never cast unasked. Selecting Walking
    /// Ballista ({X}{X}) answers with one way for each X the untapped lands
    /// can pay for and taps nothing, where it used to cast the first legal
    /// way, X = 0 with no mana floating, and the Ballista died at once. With
    /// no land at all the one way, X = 0, is still only offered. The way
    /// chosen taps for its own X and no more.
    #[test]
    fn a_spell_with_x_asks_for_it_and_taps_for_the_one_chosen() {
        let reg = leaked_catalog();
        let named = |n: &str| (1..).find(|&id| {
            let def = reg.get(id).expect("the card is in the catalog");
            reg.interner().resolve(def.name) == Some(n)
        }).unwrap();
        let deck: DeckList = [vec![named("Walking Ballista"); 20], vec![named("Mountain"); 20]].concat();
        let mut core = GameCore::new_with_decks(reg, 5, deck.clone(), deck);
        core.set_auto_pass(arcana_ai::session::AutoPass::FullControl);
        let xs = |r: &StateResponse| r.ways.iter().map(|w| w.x).collect::<Vec<_>>();
        let mut cur = core.snapshot();
        let mut with_no_land = false;
        let ballista = loop {
            let me = &cur.view.players[0];
            let lands = me.battlefield.iter().filter(|c| c.is_land).count();
            let ballista = me.hand.iter().find(|c| c.playable && c.name == "Walking Ballista").map(|c| c.id);
            let main = cur.table.stack.is_empty() && cur.view.active_player == 0;
            if let (Some(id), 0, true, false) = (ballista, lands, main, with_no_land) {
                with_no_land = true;
                let asked = core.auto_tap_and_cast(id).expect("Walking Ballista is playable");
                assert_eq!(xs(&asked), vec![Some(0)], "with no land, X = 0 is the one way: {:?}", asked.ways);
                assert!(asked.view.players[0].hand.iter().any(|c| c.id == id), "and it is offered, not cast");
            }
            if let (Some(id), true, true) = (ballista, lands >= 5, main) { break id; }
            assert!(cur.view.turn < 40, "five lands never came");
            cur = match me.hand.iter().find(|c| c.playable && c.is_land) {
                Some(c) => { let id = c.id; core.auto_tap_and_cast(id) }
                None => core.apply_index(cur.view.legal.iter().position(|a| a.label.starts_with("Pass") || a.label.starts_with("Keep")).unwrap_or(0)),
            }.expect("an offered move applies");
        };
        assert!(with_no_land, "the no-land case came up");
        let asked = core.auto_tap_and_cast(ballista).expect("Walking Ballista is playable");
        let me = &asked.view.players[0];
        assert!(me.hand.iter().any(|c| c.id == ballista), "Walking Ballista is still in hand");
        assert!(me.mana_pool == 0 && me.battlefield.iter().all(|c| !c.tapped), "nothing was tapped");
        // Five lands pay for X = 0, 1 or 2.
        assert_eq!(xs(&asked), vec![Some(0), Some(1), Some(2)], "{:?}", asked.ways);
        let labels: Vec<&str> = asked.ways.iter().map(|w| w.view.label.as_str()).collect();
        assert_eq!(labels, ["Cast Walking Ballista (X=0)", "Cast Walking Ballista (X=1)", "Cast Walking Ballista (X=2)"]);
        let way = &asked.ways[2];
        assert_eq!(way.plan.len(), 5, "four taps and the cast: {:?}", way.plan);
        let mut cast = core.apply_plan(&way.plan).expect("the way's plan applies");
        for _ in 0..4 {
            if cast.table.stack.is_empty() { break; }
            cast = core.apply_index(cast.view.legal.iter().position(|a| a.label.starts_with("Pass")).expect("a pass")).expect("it applies");
        }
        let me = &cast.view.players[0];
        let it = me.battlefield.iter().find(|c| c.name == "Walking Ballista").expect("it resolved and lived");
        assert_eq!((it.power, it.toughness), (Some(2), Some(2)), "with two counters");
        assert_eq!(me.battlefield.iter().filter(|c| c.is_land && c.tapped).count(), 4, "four lands paid, one is left");
    }

    /// A way says what it taps, and a land the player keeps is left alone.
    /// With five Mountains, Walking Ballista at X = 2 taps four. With one of
    /// the four kept, the fifth pays in its place; with two kept, only X = 1
    /// can be paid for; with all five kept, X = 0. Asking with lands kept
    /// only ever offers: a land that selecting would play at once stays in
    /// hand. The plan made with a land kept leaves that land untapped.
    #[test]
    fn a_kept_land_is_left_untapped_and_the_rest_pay() {
        let reg = leaked_catalog();
        let named = |n: &str| (1..).find(|&id| {
            let def = reg.get(id).expect("the card is in the catalog");
            reg.interner().resolve(def.name) == Some(n)
        }).unwrap();
        let deck: DeckList = [vec![named("Walking Ballista"); 20], vec![named("Mountain"); 20]].concat();
        let mut core = GameCore::new_with_decks(reg, 5, deck.clone(), deck);
        core.set_auto_pass(arcana_ai::session::AutoPass::FullControl);
        let xs = |r: &StateResponse| r.ways.iter().map(|w| w.x).collect::<Vec<_>>();
        let mut cur = core.snapshot();
        let mut offered_a_land = false;
        let ballista = loop {
            let me = &cur.view.players[0];
            let lands = me.battlefield.iter().filter(|c| c.is_land).count();
            let ballista = me.hand.iter().find(|c| c.playable && c.name == "Walking Ballista").map(|c| c.id);
            let main = cur.table.stack.is_empty() && cur.view.active_player == 0;
            if let (Some(id), true, true) = (ballista, lands >= 5, main) { break id; }
            assert!(cur.view.turn < 40, "five lands never came");
            cur = match me.hand.iter().find(|c| c.playable && c.is_land) {
                Some(c) => {
                    let id = c.id;
                    let asked = core.ways_to_cast_paying(0, id, &keeping(&[])).expect("the land can be played");
                    assert_eq!(asked.ways.len(), 1, "{:?}", asked.ways);
                    assert!(asked.view.players[0].hand.iter().any(|c| c.id == id), "asked with lands kept, a land is offered and not played");
                    offered_a_land = true;
                    core.auto_tap_and_cast(id)
                }
                None => core.apply_index(cur.view.legal.iter().position(|a| a.label.starts_with("Pass") || a.label.starts_with("Keep")).unwrap_or(0)),
            }.expect("an offered move applies");
        };
        assert!(offered_a_land, "a land was asked about");
        let asked = core.auto_tap_and_cast(ballista).expect("Walking Ballista is playable");
        let lands: Vec<ObjectId> = asked.view.players[0].battlefield.iter().filter(|c| c.is_land).map(|c| c.id).collect();
        let taps: Vec<Vec<ObjectId>> = asked.ways.iter().map(|w| w.taps.clone()).collect();
        assert_eq!(taps.iter().map(Vec::len).collect::<Vec<_>>(), [0, 2, 4], "X = 0, 1 and 2 tap none, two and four: {taps:?}");
        assert!(taps[2].iter().all(|id| lands.contains(id)) && taps[2].starts_with(&taps[1]), "lands, and the same ones first: {taps:?}");

        let kept = taps[2][0];
        let one = core.ways_to_cast_paying(0, ballista, &keeping(&[kept])).expect("four lands still pay");
        assert_eq!(xs(&one), [Some(0), Some(1), Some(2)], "{:?}", one.ways);
        assert!(one.ways.iter().all(|w| !w.taps.contains(&kept)), "the kept land is in no way's taps: {:?}", one.ways);
        assert_eq!(one.ways[2].taps.len(), 4, "the fifth land pays in its place");
        let me = &one.view.players[0];
        assert!(me.hand.iter().any(|c| c.id == ballista) && me.mana_pool == 0 && me.battlefield.iter().all(|c| !c.tapped), "asking did nothing");

        let two = core.ways_to_cast_paying(0, ballista, &keeping(&[kept, taps[2][1]])).expect("three lands still pay");
        assert_eq!(xs(&two), [Some(0), Some(1)], "{:?}", two.ways);
        let none = core.ways_to_cast_paying(0, ballista, &keeping(&lands)).expect("X = 0 costs nothing");
        assert_eq!(xs(&none), [Some(0)], "{:?}", none.ways);
        assert!(none.ways[0].taps.is_empty());

        let cast = core.apply_plan(&one.ways[2].plan).expect("the way's plan applies");
        let me = &cast.view.players[0];
        assert!(!me.battlefield.iter().find(|c| c.id == kept).expect("the kept land").tapped, "the kept land is untapped");
        assert_eq!(me.battlefield.iter().filter(|c| c.is_land && c.tapped).count(), 4, "the other four paid");
    }

    /// An ability with X in its cost is offered at every X that can be paid
    /// for, each named. Thought Dissector's "{X}, {T}: Target opponent…" used
    /// to read the same at every X, and selecting it floated no mana, so only
    /// X = 0 could be had.
    #[test]
    fn an_ability_with_x_is_offered_at_each_x() {
        let reg = leaked_catalog();
        let named = |n: &str| (1..).find(|&id| {
            let def = reg.get(id).expect("the card is in the catalog");
            reg.interner().resolve(def.name) == Some(n)
        }).unwrap();
        let deck: DeckList = [vec![named("Thought Dissector"); 20], vec![named("Island"); 20]].concat();
        let mut core = GameCore::new_with_decks(reg, 5, deck.clone(), deck);
        core.set_auto_pass(arcana_ai::session::AutoPass::FullControl);
        let mut cur = core.snapshot();
        let dissector = loop {
            let me = &cur.view.players[0];
            let main = cur.table.stack.is_empty() && cur.view.active_player == 0;
            let out = me.battlefield.iter().find(|c| c.name == "Thought Dissector");
            let ready = me.battlefield.iter().filter(|c| c.is_land && !c.tapped).count();
            if let (Some(c), true, true) = (out.filter(|c| c.activatable && !c.tapped), ready >= 5, main) { break c.id; }
            assert!(cur.view.turn < 40, "the Dissector and five lands never came");
            let cast = me.hand.iter().find(|c| c.playable && (c.is_land || (out.is_none() && main))).map(|c| c.id);
            cur = match cast {
                Some(id) => core.auto_tap_and_cast(id),
                None => core.apply_index(cur.view.legal.iter().position(|a| a.label.starts_with("Pass") || a.label.starts_with("Keep")).unwrap_or(0)),
            }.expect("an offered move applies");
        };
        let lands = cur.view.players[0].battlefield.iter().filter(|c| c.is_land && !c.tapped).count() as u32;
        let asked = core.auto_tap_and_activate(dissector).expect("the Dissector can be used");
        let me = &asked.view.players[0];
        assert!(me.mana_pool == 0 && me.battlefield.iter().all(|c| !c.tapped), "nothing was tapped");
        assert_eq!(asked.ways.iter().map(|w| w.x).collect::<Vec<_>>(), (0..=lands).map(Some).collect::<Vec<_>>(), "{:?}", asked.ways);
        for w in &asked.ways {
            let x = w.x.unwrap();
            assert!(w.view.label.contains(&format!(" (X={x}) → ")), "{}", w.view.label);
            assert_eq!(w.view.targets, vec![TargetRef { object: None, player: Some(1) }]);
            assert_eq!(w.plan.len() as u32, x + 1, "X taps and the ability: {:?}", w.plan);
            assert_eq!(w.taps.len() as u32, x, "and it says which: {:?}", w.taps);
        }
        let kept = asked.ways[1].taps[0];
        let fewer = core.ways_to_activate_keeping(0, dissector, &[kept]).expect("the other lands pay");
        assert_eq!(fewer.ways.iter().map(|w| w.x).collect::<Vec<_>>(), (0..lands).map(Some).collect::<Vec<_>>(), "one X fewer: {:?}", fewer.ways);
        assert!(fewer.ways.iter().all(|w| !w.taps.contains(&kept)), "the kept land is in no way's taps");
        assert!(fewer.view.players[0].battlefield.iter().all(|c| !c.tapped), "and asking tapped nothing");
        let used = core.apply_plan(&asked.ways[2].plan).expect("the way's plan applies");
        let me = &used.view.players[0];
        assert_eq!(me.battlefield.iter().filter(|c| c.is_land && c.tapped).count(), 2, "two lands paid for X = 2");
        assert!(me.battlefield.iter().any(|c| c.id == dissector && c.tapped), "and the Dissector tapped");
    }

    /// Play a deck of `cards` against one of lands only, the first of them:
    /// up to `lands` lands and whatever `cast` names, until nothing of the
    /// player's is tapped in a main phase and `ready` finds a card to ask
    /// about.
    fn play_until(
        cards: &[(&str, usize)], seed: u64, lands: usize, cast: &[&str], ready: impl Fn(&StateResponse) -> Option<ObjectId>,
    ) -> (GameCore, ObjectId) {
        let reg = leaked_catalog();
        let deck: DeckList = cards.iter()
            .flat_map(|&(n, k)| vec![reg.card_id_by_name(n).unwrap_or_else(|| panic!("no {n}")); k]).collect();
        let other = vec![deck[0]; 40];
        let mut core = GameCore::new_with_decks(reg, seed, deck, other);
        core.set_auto_pass(arcana_ai::session::AutoPass::FullControl);
        let mut cur = core.snapshot();
        loop {
            let main = cur.table.stack.is_empty() && cur.view.active_player == 0 && cur.view.phase.ends_with("Main");
            let untapped = cur.view.players[0].battlefield.iter().all(|c| !c.tapped);
            if let (true, Some(id)) = (main && untapped, ready(&cur)) { return (core, id); }
            assert!(cur.view.turn < 40 && cur.view.game_over.is_none(), "the board never came");
            let out = cur.view.players[0].battlefield.iter().filter(|c| c.is_land).count();
            let next = cur.view.players[0].hand.iter()
                .find(|c| c.playable && main && if c.is_land { out < lands } else { cast.contains(&c.name.as_str()) }).map(|c| c.id);
            let asked = next.map(|id| core.auto_tap_and_cast(id).expect("a playable card can be played"));
            cur = match asked {
                Some(r) if r.ways.is_empty() => r,
                Some(r) => core.apply_plan(&r.ways[0].plan).expect("an offered way applies"),
                None => {
                    let i = cur.view.legal.iter().position(|a| ["Pass", "Keep", "No attack", "Attack with nothing"].iter().any(|p| a.label.starts_with(p)));
                    core.apply_index(i.unwrap_or(0)).expect("a listed action applies")
                }
            };
        }
    }

    fn naming(cards: &[ObjectId]) -> PayWish { PayWish { keep: Vec::new(), with: Some(cards.to_vec()) } }

    /// Every subset of `of`.
    fn subsets(of: &[ObjectId]) -> Vec<Vec<ObjectId>> {
        (0..1u32 << of.len()).map(|bits| of.iter().enumerate()
            .filter(|(i, _)| bits >> i & 1 == 1).map(|(_, &id)| id).collect()).collect()
    }

    /// A spell with convoke is never cast unasked while a creature could help
    /// to pay: the answer names the creatures, and any of them may be chosen,
    /// alike or not. Mana pays what they don't. A set that doesn't pay gets
    /// no way and is no error.
    #[test]
    fn a_player_names_the_creatures_that_convoke() {
        let (mut core, stoke) = play_until(
            &[("Mountain", 18), ("Memnite", 12), ("Raging Goblin", 6), ("Stoke the Flames", 6)], 3, 3, &["Memnite", "Raging Goblin"],
            |s| {
                let me = &s.view.players[0];
                let out = |name: &str| me.battlefield.iter().filter(|c| c.name == name).count();
                me.hand.iter().find(|c| c.name == "Stoke the Flames")
                    .filter(|_| out("Mountain") == 3 && out("Memnite") >= 3 && out("Raging Goblin") >= 2).map(|c| c.id)
            });
        let asked = core.auto_tap_and_cast(stoke).expect("Stoke the Flames can be cast");
        let me = asked.view.players[0].clone();
        assert!(me.battlefield.iter().all(|c| !c.tapped) && me.hand.iter().any(|c| c.id == stoke), "it was only offered");
        let mut creatures: Vec<ObjectId> = me.battlefield.iter().filter(|c| !c.is_land).map(|c| c.id).collect();
        creatures.sort_unstable();
        assert_eq!(asked.helpers, creatures, "every untapped creature may help");
        assert!(asked.ways.iter().all(|w| w.with.len() + w.taps.len() == 4), "a way says what it taps: {:?}", asked.ways);

        let lands = me.battlefield.iter().filter(|c| c.is_land).count();
        let goblins: Vec<ObjectId> = me.battlefield.iter().filter(|c| c.name == "Raging Goblin").map(|c| c.id).collect();
        let (mut paid, mut not) = (0, 0);
        for set in subsets(&creatures) {
            // {2}{R}{R}: a land or a Goblin pays for {R}, a Memnite for {1}.
            let red = set.iter().filter(|c| goblins.contains(c)).count();
            let pays = set.len() <= 4 && 4 - set.len() <= lands && red + 4 - set.len() >= 2;
            let named = core.ways_to_cast_paying(0, stoke, &naming(&set)).expect("asking is no error");
            assert_eq!(!named.ways.is_empty(), pays, "{set:?}: {:?}", named.ways);
            assert_eq!(named.helpers, creatures);
            assert!(named.view.players[0].battlefield.iter().all(|c| !c.tapped), "asking taps nothing");
            for w in &named.ways {
                assert_eq!((&w.with, w.taps.len()), (&set, 4 - set.len()));
            }
            if pays { paid += 1 } else { not += 1 }
        }
        assert!(paid > 10 && not > 3, "{paid} sets pay and {not} don't");

        // A creature kept untapped helps in no way.
        let kept = core.ways_to_cast_paying(0, stoke, &keeping(&[creatures[0]])).expect("the others still pay");
        assert!(kept.ways.iter().all(|w| !w.with.contains(&creatures[0])));
        // What is another's, or no creature, can't be named.
        let mountain = me.battlefield.iter().find(|c| c.is_land).unwrap().id;
        assert!(core.ways_to_cast_paying(0, stoke, &naming(&[mountain])).unwrap().ways.is_empty());

        let two = [creatures[1], creatures[3]];
        let named = core.ways_to_cast_paying(0, stoke, &naming(&two)).unwrap();
        let after = core.apply_plan(&named.ways[0].plan).expect("the way applies");
        for c in &after.view.players[0].battlefield {
            if !c.is_land { assert_eq!(c.tapped, two.contains(&c.id), "exactly the two named are tapped"); }
        }
        assert!(matches!(core.apply_plan(&named.ways[0].plan), Err(ApplyError::StalePlan { step: 0 })));
    }

    /// The same for delve: the cards exiled are the player's to name, even
    /// when there is one way to cast the card and it has no target.
    #[test]
    fn a_player_names_the_cards_that_are_delved() {
        let (mut core, cruise) = play_until(
            &[("Island", 20), ("Thought Scour", 12), ("Treasure Cruise", 8)], 4, 5, &["Thought Scour"],
            |s| {
                let me = &s.view.players[0];
                let lands = me.battlefield.iter().filter(|c| c.is_land && !c.tapped).count();
                me.hand.iter().find(|c| c.name == "Treasure Cruise").filter(|_| lands >= 4 && me.graveyard.len() >= 5).map(|c| c.id)
            });
        let asked = core.auto_tap_and_cast(cruise).expect("Treasure Cruise can be cast");
        let me = asked.view.players[0].clone();
        assert!(me.hand.iter().any(|c| c.id == cruise) && me.exile.is_empty(), "it was only offered");
        let mut graveyard: Vec<ObjectId> = me.graveyard.iter().map(|c| c.id).collect();
        graveyard.sort_unstable();
        assert_eq!(asked.helpers, graveyard);
        let lands = me.battlefield.iter().filter(|c| c.is_land).count();
        for n in 0..=graveyard.len().min(8) {
            let named = core.ways_to_cast_paying(0, cruise, &naming(&graveyard[graveyard.len() - n..])).unwrap();
            assert_eq!(named.ways.len(), usize::from(n < 8 && 8 - n <= lands), "{n} cards and {lands} lands");
        }
        let need = 8 - lands.min(7);
        let mut chosen = vec![graveyard[0]];
        chosen.extend(&graveyard[graveyard.len() + 1 - need.max(2)..]);
        let named = core.ways_to_cast_paying(0, cruise, &naming(&chosen)).unwrap();
        let after = core.apply_plan(&named.ways[0].plan).expect("the way applies");
        // A card is a new object once it has moved, so those left are told apart.
        let me = &after.view.players[0];
        assert_eq!(me.exile.len(), chosen.len());
        assert!(graveyard.iter().all(|&id| me.graveyard.iter().any(|c| c.id == id) != chosen.contains(&id)),
            "exactly the named cards are exiled");
    }

    /// The table is shown what became public and what came and went: the
    /// cards an opponent's Thought Scour mills, an opponent's spell that
    /// resolved unanswered, and an opponent's ability that
    /// resolved while this seat was skipping ahead. Nobody is shown their own
    /// ability, and each thing is shown once.
    #[test]
    fn the_table_is_shown_milled_cards_and_abilities_that_came_and_went() {
        let reg = leaked_catalog();
        let named = |n: &str| (1..).find(|&id| {
            let def = reg.get(id).expect("the card is in the catalog");
            reg.interner().resolve(def.name) == Some(n)
        }).unwrap();
        let deck0: DeckList = [vec![named("Thought Scour"); 10], vec![named("Island"); 30]].concat();
        let deck1: DeckList = [vec![named("Basking Rootwalla"); 8], vec![named("Borderland Ranger"); 6], vec![named("Forest"); 26]].concat();
        let mut core = GameCore::new_two_human(reg, 7, deck0, deck1, 0);
        let (mut seen, mut theirs): (Vec<Seen>, Vec<Seen>) = (Vec::new(), Vec::new());
        let (mut scoured, mut pumped) = (false, false);
        // One Ranger is enough.
        let seen_by_them_ranger = |s: &StateResponse| s.view.players[1].battlefield.iter().any(|c| c.name == "Borderland Ranger");
        seen.extend(core.snapshot_for(0).seen);
        for _ in 0..2000 {
            let Some(seat) = core.awaiting_seat() else { break };
            let s = core.snapshot_for(seat);
            if seat == 0 { seen.extend(s.seen.clone()) } else { theirs.extend(s.seen.clone()) }
            if s.view.game_over.is_some() || pumped && seen_by_them_ranger(&s) && s.table.stack.is_empty() && seat == 0 { break; }
            let me = &s.view.players[seat as usize];
            let id_of = |name: &str| me.hand.iter().find(|c| c.name == name && c.playable).map(|c| c.id);
            let land = me.hand.iter().find(|c| c.playable && c.is_land).map(|c| c.id);
            let r = if let (0, false, Some(id)) = (seat, scoured, id_of("Thought Scour")) {
                scoured = true;
                let asked = core.auto_tap_and_cast_for(0, id).expect("Thought Scour is playable");
                let way = asked.ways.iter().find(|w| w.view.targets == vec![TargetRef { object: None, player: Some(1) }])
                    .expect("it can aim at the opponent").plan.clone();
                core.apply_plan_for(0, &way)
            } else if let (1, true, false, Some(id)) = (seat, scoured, pumped,
                    me.battlefield.iter().find(|c| c.name == "Basking Rootwalla" && c.activatable).map(|c| c.id)) {
                pumped = true;
                // Seat 0 skips ahead, so the pump resolves without stopping it.
                core.session.set_pass_until(0, Some(arcana_ai::session::PassUntil::MyNextTurn));
                core.auto_tap_and_activate_for(1, id)
            } else if let Some(id) = land.or_else(|| if seat == 1 && scoured {
                id_of("Borderland Ranger").filter(|_| !seen_by_them_ranger(&s)).or_else(|| id_of("Basking Rootwalla"))
            } else { None }) {
                core.auto_tap_and_cast_for(seat, id)
            } else {
                let i = s.view.legal.iter().position(|a| a.label.starts_with("Pass") || a.label.starts_with("Keep")).unwrap_or(0);
                core.apply_index_for(seat, i)
            };
            let r = r.expect("an offered move applies");
            if seat == 0 { seen.extend(r.seen) } else { theirs.extend(r.seen) }
        }
        assert!(scoured && pumped, "both happened (scoured {scoured}, pumped {pumped})");
        assert!(seen_by_them_ranger(&core.snapshot_for(1)), "Borderland Ranger entered");
        // Looking again shows nothing again.
        for _ in 0..2 { seen.extend(core.snapshot_for(0).seen); theirs.extend(core.snapshot_for(1).seen); }
        let milled: Vec<_> = seen.iter().filter(|s| s.how == "mill" && s.by == 1).collect();
        assert_eq!(milled.len(), 2, "the two milled cards, once each: {seen:?}");
        assert!(milled.iter().all(|s| s.card.name == "Basking Rootwalla" || s.card.name == "Forest"));
        let pump: Vec<_> = seen.iter().filter(|s| s.how == "ability").collect();
        assert_eq!(pump.len(), 1, "the pump, once: {seen:?}");
        assert_eq!((pump[0].by, pump[0].card.name.as_str()), (1, "Basking Rootwalla"));
        assert!(pump[0].text.as_deref().is_some_and(|t| t.contains("+2/+2")), "{:?}", pump[0].text);
        assert!(theirs.iter().all(|s| s.how != "ability"), "nobody is shown their own ability: {theirs:?}");
        // A spell seat 1 cast that resolved without stopping seat 0: the card,
        // where it went, once. One that stopped a seat was on the table for
        // it (the Ranger for seat 0, Thought Scour for seat 1) and is not
        // shown again; nobody is shown their own.
        let cast: Vec<_> = seen.iter().filter(|s| s.how == "cast").collect();
        assert_eq!(cast.iter().map(|s| (s.by, s.card.name.as_str())).collect::<Vec<_>>(), [(1, "Basking Rootwalla")], "{seen:?}");
        assert!(theirs.iter().all(|s| s.how != "cast"), "{theirs:?}");
        // Borderland Ranger's land, revealed on its way to their hand.
        let revealed: Vec<_> = seen.iter().filter(|s| s.how == "reveal").collect();
        assert!(!revealed.is_empty() && revealed.iter().all(|s| s.by == 1 && s.card.name == "Forest"), "{seen:?}");
        assert!(theirs.iter().all(|s| s.how != "reveal"), "nobody is shown their own reveal: {theirs:?}");
    }

    /// A suggested attack says which creatures it sends, so that the table can
    /// write a chance on the attack the player is putting together.
    #[test]
    fn a_suggested_attack_says_whom_it_sends() {
        let reg = leaked_catalog();
        let (human, opponent) = (arcana_ai::deckeval::sample_deck(reg, 3), arcana_ai::deckeval::sample_deck(reg, 9));
        let mut core = GameCore::new_with_decks(reg, 5, human, opponent);
        let mut cur = core.snapshot();
        for _ in 0..400 {
            assert!(cur.view.game_over.is_none(), "the game reaches an attack");
            if let Some(prompt) = cur.combat.as_ref().filter(|c| c.kind == CombatKind::Attackers) {
                let may: Vec<_> = prompt.attackers.iter().map(|a| a.id).collect();
                let lines = core.suggest(false);
                assert!(!lines.is_empty());
                for l in &lines {
                    let sends = l.sends.as_ref().expect("an attack says whom it sends");
                    assert!(sends.iter().all(|(id, block)| may.contains(id) && block.is_none()));
                    assert_eq!(sends.is_empty(), l.label == "Attack with nothing");
                }
                return;
            }
            let hand = cur.view.players[0].hand.iter().find(|c| c.playable).map(|c| c.id);
            cur = match hand.map(|id| core.auto_tap_and_cast(id)) {
                Some(Ok(s)) => s,
                _ => {
                    let idx = cur.view.legal.iter()
                        .position(|a| a.label != "Concede" && !a.label.starts_with("Mulligan")).unwrap_or(0);
                    core.apply_index(idx).expect("a legal index applies")
                }
            };
        }
        panic!("no attack in 400 moves");
    }

    // ---- Phase 1: seat-aware core (networked-duel foundation) --------------

    /// A two-HUMAN game on one `GameCore` (no bot) — the shape a networked duel
    /// runs. Tests reach into the private fields directly (child module).
    fn two_human_core(reg: &'static CardRegistry, seed: u64) -> GameCore {
        let deck = arcana_ai::deckeval::sample_deck(reg, DECK_SEED);
        let seats = vec![Seat::Human, Seat::Human];
        let session = Session::new(vec![deck.clone(), deck], reg, seats, seed);
        bare_core(reg, session)
    }

    /// A `GameCore` over `session` with nothing attached: no origin, no game
    /// store, no reviewer. The one place the tests name every field, so a
    /// new field is added here and nowhere else.
    fn bare_core(reg: &'static CardRegistry, session: Session<'static>) -> GameCore {
        GameCore { reg, events_seen: GameCore::fresh_event_cursor(&session), abilities_seen: Vec::new(), known_seen: Vec::new(), told: Default::default(), session, legal: Vec::new(), awaiting: None,
                   origin: None, keep: None, reviewer: None, saved: None }
    }

    /// With two human seats sharing one game, each seat's snapshot is from ITS
    /// OWN perspective: the seat to act sees its hand + legal actions; the other
    /// sees its own hand (opponent's hidden) and NO actions ("waiting").
    #[test]
    fn two_human_seats_each_get_their_own_perspective() {
        let reg = leaked_catalog();
        let mut core = two_human_core(reg, 7);

        // Populate `awaiting` and learn who acts first.
        core.snapshot_for(0);
        let actor = core.awaiting_seat().expect("someone must be to act");
        let waiter = 1 - actor;

        let s_actor = core.snapshot_for(actor);
        let s_wait = core.snapshot_for(waiter);

        // Perspective is each seat's own.
        assert_eq!(s_actor.view.perspective, actor);
        assert_eq!(s_wait.view.perspective, waiter);

        // Only the acting seat is given a decision.
        assert!(!s_actor.view.legal.is_empty(), "actor faces a real decision");
        assert!(s_wait.view.legal.is_empty(), "the waiting seat has no actions");

        // Each sees its own hand; the opponent's is hidden in both views.
        let a = actor as usize;
        let w = waiter as usize;
        assert_eq!(s_actor.view.players[a].hand.len(), s_actor.view.players[a].hand_count,
            "actor sees its own hand");
        assert!(s_actor.view.players[w].hand.is_empty(), "opponent hand hidden from actor");
        assert_eq!(s_wait.view.players[w].hand.len(), s_wait.view.players[w].hand_count,
            "waiter sees its own hand");
        assert!(s_wait.view.players[a].hand.is_empty(), "opponent hand hidden from waiter");
    }

    /// A seat may only act on its own turn: the off-turn seat is rejected with
    /// `NotYourTurn` (never mutating the game), while the acting seat succeeds.
    #[test]
    fn acting_out_of_turn_is_rejected() {
        let reg = leaked_catalog();
        let mut core = two_human_core(reg, 7);
        core.snapshot_for(0);
        let actor = core.awaiting_seat().expect("someone must be to act");
        let waiter = 1 - actor;

        assert_eq!(
            core.apply_index_for(waiter, 0),
            Err(ApplyError::NotYourTurn { seat: waiter, awaiting: Some(actor) }),
            "the off-turn seat can't act");
        // The actor can act, and after it does the turn passes to the other seat.
        assert!(core.apply_index_for(actor, 0).is_ok(), "the on-turn seat can act");
    }

    /// The 5 rival personalities derive DISTINCT play-styles from their decks
    /// (not the old monostyle) — the red rival isn't a control deck, white/blue
    /// rivals control, green grinds balanced, and the roster spans ≥2 styles.
    #[test]
    fn personalities_derive_distinct_playstyles() {
        let reg = leaked_catalog();
        let ps = personalities(reg);
        let style_of = |id: &str| {
            let p = ps.iter().find(|p| p.id == id).expect("roster has this rival");
            derive_playstyle(reg, &p.deck)
        };
        assert_eq!(style_of("cleric"), Playstyle::Controlling, "white rival stabilizes");
        assert_eq!(style_of("tempest"), Playstyle::Controlling, "blue rival controls");
        assert_eq!(style_of("wildspeaker"), Playstyle::Balanced, "green rival grinds");
        assert_ne!(style_of("pyromancer"), Playstyle::Controlling, "the red rival isn't control");

        let styles: std::collections::HashSet<_> =
            ps.iter().map(|p| derive_playstyle(reg, &p.deck)).collect();
        assert!(styles.len() >= 2, "personalities span multiple styles, got {styles:?}");

        // A personality game builds a bot with the derived style and is playable.
        let cfg = MatchConfig {
            seats: vec![
                SeatSpec::Local { profile: PlayerProfile { name: "me".into() },
                    deck: arcana_ai::deckeval::sample_deck(reg, DECK_SEED), identity: DeckIdentity::default() },
                SeatSpec::Bot { profile: ps[0].profile.clone(), agenda: ps[0].agenda.clone(),
                    deck: ps[0].deck.clone(), identity: ps[0].identity.clone(), difficulty: Difficulty::Easy },
            ],
            first_player: FirstPlayer::Random,
            seed: 1,
        };
        let mut core = GameCore::from_match_config(reg, &cfg).expect("styled bot game builds");
        assert!(core.snapshot().view.game_over.is_none(), "a fresh styled game is live");
    }

    /// Persistence round-trip: playing a two-human game, then rebuilding it from
    /// its recorded transcript (`resume_two_human`), lands on the SAME state —
    /// same to-move seat, turn, legal count, and both players' life. This is the
    /// core of networked-match restart recovery.
    #[test]
    fn resume_two_human_reproduces_state() {
        let reg = leaked_catalog();
        let deck0 = arcana_ai::deckeval::sample_deck(reg, 7);
        let deck1 = arcana_ai::deckeval::sample_deck(reg, 9);

        // Drive one ply on `core`: whichever seat is to act plays a developing
        // action (falling back to index 0). Returns false at game over / no move.
        fn play_one(core: &mut GameCore) -> bool {
            for seat in [0u8, 1] {
                let s = core.snapshot_for(seat);
                if s.view.game_over.is_some() {
                    return false;
                }
                if !s.view.legal.is_empty() {
                    let idx = s.view.legal.iter().position(|a| {
                        let l = a.label.as_str();
                        !l.starts_with("Pass") && l != "Concede" && !l.starts_with("Mulligan")
                    }).unwrap_or(0);
                    let _ = core.apply_index_for(seat, idx);
                    return true;
                }
            }
            false
        }

        let mut a = GameCore::new_two_human(reg, 123, deck0.clone(), deck1.clone(), 0);
        for _ in 0..12 {
            if !play_one(&mut a) {
                break;
            }
        }
        let transcript = a.record().actions.clone();
        assert!(!transcript.is_empty(), "the game recorded some actions");

        // Rebuild from the transcript and compare the resulting decision state.
        let mut b = GameCore::resume_two_human(reg, 123, deck0, deck1, 0, &transcript, true).expect("it replays");
        assert_eq!(b.record().actions.len(), transcript.len(),
            "the resumed record replays the whole transcript");
        for seat in [0u8, 1] {
            let sa = a.snapshot_for(seat);
            let sb = b.snapshot_for(seat);
            assert_eq!(sa.view.turn, sb.view.turn, "same turn after resume");
            assert_eq!(sa.view.legal.len(), sb.view.legal.len(),
                "same legal-action count for seat {seat}");
            for p in 0..2 {
                assert_eq!(sa.view.players[p].life, sb.view.players[p].life,
                    "same life for player {p}");
                assert_eq!(sa.view.players[p].hand_count, sb.view.players[p].hand_count,
                    "same hand size for player {p}");
            }
        }
    }

    /// A two-human game some way in: up to `most` moves, each the listed one
    /// that `pick` names out of so many.
    fn two_human_game(
        reg: &'static CardRegistry, seed: u64, most: usize, mut pick: impl FnMut(usize) -> usize,
    ) -> (GameCore, [Vec<CardId>; 2]) {
        let decks = [seed, seed + 1].map(|s| arcana_ai::deckeval::sample_deck(reg, s));
        let mut core = GameCore::new_two_human(reg, seed, decks[0].clone(), decks[1].clone(), 0);
        for _ in 0..most {
            let Some((seat, s)) = [0u8, 1].map(|p| (p, core.snapshot_for(p))).into_iter()
                .find(|(_, s)| !s.view.legal.is_empty()) else { break };
            let live: Vec<usize> = (0..s.view.legal.len()).filter(|&i| s.view.legal[i].label != "Concede").collect();
            core.apply_index_for(seat, live[pick(live.len())]).expect("a listed move");
        }
        (core, decks)
    }

    /// A match written to disk and read back is taken up again whatever was
    /// played in it: whole games of moves picked at random, resumed from the
    /// end and from the middle, with the same choices waiting.
    #[test]
    fn a_match_played_at_random_is_resumed() {
        let reg = leaked_catalog();
        for seed in [3u64, 4, 5] {
            let mut x = seed;
            let (mut core, [d0, d1]) = two_human_game(reg, seed, 400, |n| {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                (x >> 33) as usize % n
            });
            let stored = serde_json::to_string(&core.record().actions).unwrap();
            let moves: Vec<Action> = serde_json::from_str(&stored).unwrap();
            assert!(moves.len() > 100, "seed {seed}: {} moves", moves.len());
            GameCore::resume_two_human(reg, seed, d0.clone(), d1.clone(), 0, &moves[..moves.len() / 2], true)
                .unwrap_or_else(|why| panic!("seed {seed}, halfway: {why}"));
            let mut back = GameCore::resume_two_human(reg, seed, d0, d1, 0, &moves, true)
                .unwrap_or_else(|why| panic!("seed {seed}: {why}"));
            for p in [0, 1] {
                let labels = |c: &mut GameCore| c.snapshot_for(p).view.legal.into_iter().map(|l| l.label).collect::<Vec<_>>();
                assert_eq!(labels(&mut core), labels(&mut back), "seed {seed}, seat {p}");
            }
        }
    }

    /// A game of creatures that watch creatures enter, played with the first
    /// thing there is to do, up to the point where `at` holds of what the
    /// player to act is shown. Gives the seat with it.
    fn watchers_until(core: &mut GameCore, at: impl Fn(&StateResponse) -> bool) -> (PlayerId, StateResponse) {
        for _ in 0..600 {
            let (seat, s) = [0u8, 1].map(|p| (p, core.snapshot_for(p))).into_iter()
                .find(|(_, s)| !s.view.legal.is_empty()).expect("the game goes on");
            if at(&s) { return (seat, s); }
            let start = ["Keep", "Play ", "Soul", "Attack with nothing", "Pass"];
            let land = s.view.legal.iter().any(|l| l.label.starts_with("Play "));
            let spell = s.view.players[seat as usize].hand.iter().find(|c| !land && c.playable && !c.is_land);
            if spell.is_some_and(|c| core.auto_tap_and_cast_for(seat, c.id).is_ok()) { continue; }
            let i = start.iter().find_map(|p| s.view.legal.iter().position(|l| l.label.starts_with(p))).unwrap_or(0);
            core.apply_index_for(seat, i).expect("a listed move");
        }
        panic!("it never came to that");
    }

    fn watchers(reg: &'static CardRegistry) -> Vec<CardId> {
        [("Plains", 24), ("Soul Warden", 18), ("Soul's Attendant", 18)].iter()
            .flat_map(|(name, n)| vec![reg.card_id_by_name(name).unwrap(); *n]).collect()
    }

    /// A player asked to order their triggered abilities (CR 603.3b) picks
    /// them one by one, each a button that says what set it off, or says that
    /// any order will do and is not asked again about these.
    #[test]
    fn a_player_orders_their_triggers_or_says_any_order() {
        let reg = leaked_catalog();
        let mut core = GameCore::new_two_human(reg, 5, watchers(reg), watchers(reg), 0);
        let asks = |s: &StateResponse| s.view.legal.iter().any(|l| l.label.contains(" entered"));
        // Two waiting: the one pick settles both, so there is nothing to skip.
        let (seat, two) = watchers_until(&mut core, asks);
        let labels: Vec<&str> = two.view.legal.iter().map(|l| l.label.as_str()).collect();
        assert!(labels.iter().all(|l| l.contains(" entered") || *l == "Concede") && labels.len() == 3, "{labels:?}");
        assert!(two.view.legal.iter().all(|l| l.source.is_none() && l.targets.is_empty()), "each is a button");
        assert!(two.view.prompt.as_deref().unwrap().starts_with("Choose which ability goes on the stack next"));
        assert!(core.apply_index_for(seat, two.view.legal.len()).is_err(), "it was not offered");

        let (seat, more) = watchers_until(&mut core, |s| s.view.legal.iter().any(|l| l.label == ANY_ORDER));
        let any = more.view.legal.last().unwrap();
        assert_eq!((any.label.as_str(), any.index), (ANY_ORDER, more.view.legal.len() - 1));
        let after = core.apply_index_for(seat, any.index).unwrap();
        assert!(!asks(&after), "{:?}", after.view.legal.iter().map(|l| &l.label).collect::<Vec<_>>());
        // The next creature is a new batch.
        watchers_until(&mut core, asks);
    }

    /// A match (seed 42) of creatures that watch creatures enter and lands
    /// that scry, both with the deck given back, in which every order was
    /// answered with the first option, the engine's own order from before it
    /// asked. With it, its moves as a build that did not ask would have
    /// written them: without those answers, and with the later choices
    /// numbered as if they had not been.
    pub(crate) fn a_match_and_its_older_transcript(reg: &'static CardRegistry) -> (GameCore, Vec<CardId>, Vec<Action>) {
        use arcana_core::actions::ChoiceResponse;
        let deck: Vec<CardId> = [("Plains", 12), ("Temple of Enlightenment", 12), ("Soul Warden", 18), ("Soul's Attendant", 18)].iter()
            .flat_map(|(name, n)| vec![reg.card_id_by_name(name).unwrap(); *n]).collect();
        let mut core = GameCore::new_two_human(reg, 42, deck.clone(), deck.clone(), 0);
        let asks = |s: &StateResponse| s.view.legal.iter().any(|l| l.label.contains(" entered"));
        for _ in 0..6 {
            let (seat, _) = watchers_until(&mut core, asks);
            core.apply_index_for(seat, 0).unwrap();
        }
        // The last move is one the older build would have too.
        let (seat, _) = watchers_until(&mut core, |s| !asks(s));
        core.apply_index_for(seat, 0).unwrap();
        core.snapshot_for(0);
        let (mut old, mut gone, mut later) = (Vec::new(), 0, 0);
        for a in &core.record().actions {
            let mut a = a.clone();
            if let Action::SubmitResolutionChoice { id, response } = &mut a {
                if matches!(response, ChoiceResponse::NextTrigger { .. }) { gone += 1; continue; }
                *id -= gone;
                later += usize::from(gone > 0);
            }
            old.push(a);
        }
        assert!(gone >= 6 && later > 0, "{gone} orders and {later} choices after them: the match does not test this");
        (core, deck, old)
    }

    /// A match from before the engine asked for the order of triggers is
    /// taken up again with the order it had, its later choices answered as
    /// they were. One that says it was asked, and has no answer, is not.
    #[test]
    fn a_match_from_before_triggers_were_ordered_is_resumed() {
        let reg = leaked_catalog();
        let (core, deck, old) = a_match_and_its_older_transcript(reg);
        let new = core.record().actions.clone();
        let resume = |moves: &[Action], asks| GameCore::resume_two_human(reg, 42, deck.clone(), deck.clone(), 0, moves, asks);
        let mut back = resume(&old, false).unwrap();
        assert!(back.record().actions == new, "{} moves of {}", back.record().actions.len(), new.len());
        assert!(back.record().asks_order && back.awaiting_seat().is_none());
        back.snapshot_for(0);
        let why = resume(&old, true).err().expect("it lacks the answers");
        assert!(why.ends_with("is not legal in this version"), "{why}");
        // A move that is not legal is still refused, by its number in the file.
        let mut off = old.clone();
        let last = off.len();
        off.push(Action::SubmitResolutionChoice { id: 0, response: arcana_core::actions::ChoiceResponse::NextTrigger { pick: 9 } });
        assert_eq!(resume(&off, false).err(), Some(format!("move {} of {} is not legal in this version", last + 1, last + 1)));
    }

    /// The moves a player puts together are not all in the list: an attack
    /// and a block are held to the rules, and the cards put on the bottom
    /// for a mulligan to the number owed and the hand they come from. A
    /// match with such a move in it is resumed.
    #[test]
    fn a_move_put_together_by_a_player_is_held_to_its_own_check() {
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::types::{PtValue, TypeLine};
        use arcana_core::zones::Zone;
        let mut s = GameState::new(2, 0);
        let mut bear = |owner| {
            let id = s.allocate_object_id();
            let mut obj = GameObject::new(id, owner, Zone::Battlefield, 0, Characteristics {
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(2)),
                toughness: Some(PtValue::Fixed(2)),
                ..Default::default()
            });
            obj.status.summoning_sick = false;
            s.objects.insert(obj);
            id
        };
        let (atk, def) = (bear(0), bear(1));
        s.enter_declare_attackers();
        let attack = |attacker| Action::DeclareAttackers {
            attackers: vec![AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }] };
        let may = |s: &GameState, a: &Action| arcana_core::legal_actions::check_action(s, a, &CardRegistry::new()).is_ok();
        assert!(may(&s, &attack(atk)));
        assert!(!may(&s, &attack(def)), "not the attacker's own creature");
        assert!(!may(&s, &Action::PassPriority), "the attack comes first");
        s.apply_declared_attackers(vec![AttackerDeclaration { attacker: atk, defending: DefendingEntity::Player(1) }]);
        s.enter_declare_blockers();
        s.priority.give_to(1);
        let block = |blocker| Action::DeclareBlockers { blockers: vec![BlockerDeclaration { blocker, blocking: atk }] };
        assert!(may(&s, &block(def)));
        assert!(!may(&s, &block(atk)));

        // Seat 0 takes a mulligan, keeps, and puts its last card on the
        // bottom; the list names its first.
        let reg = leaked_catalog();
        let decks = [7, 9].map(|s| arcana_ai::deckeval::sample_deck(reg, s));
        let mut core = GameCore::new_two_human(reg, 123, decks[0].clone(), decks[1].clone(), 0);
        let press = |core: &mut GameCore, seat, label: &str| {
            let s = core.snapshot_for(seat);
            let i = s.view.legal.iter().position(|l| l.label.starts_with(label)).unwrap_or_else(|| panic!("{label}"));
            core.apply_index_for(seat, i).unwrap();
        };
        press(&mut core, 0, "Mulligan");
        for _ in 0..4 {
            if core.snapshot_for(0).bottom.is_some() { break; }
            let seat = core.awaiting_seat().expect("someone is choosing");
            press(&mut core, seat, "Keep");
        }
        let hand: Vec<ObjectId> = core.snapshot_for(0).view.players[0].hand.iter().map(|c| c.id).collect();
        let last = Action::BottomCards(vec![*hand.last().unwrap()]);
        assert!(!core.legal.contains(&last), "the list names another card");
        core.bottom_cards_for(0, vec![*hand.last().unwrap()]).unwrap();
        let moves = core.record().actions.clone();
        assert!(moves.contains(&last));
        let resume = |moves: &[Action]| GameCore::resume_two_human(reg, 123, decks[0].clone(), decks[1].clone(), 0, moves, true).map(|_| ());
        assert_eq!(resume(&moves), Ok(()));
        // One card too many is not what was owed.
        let mut greedy = moves.clone();
        let at = greedy.iter().position(|a| *a == last).unwrap();
        greedy[at] = Action::BottomCards(hand[..2].to_vec());
        assert_eq!(resume(&greedy), Err(format!("move {} of {} is not legal in this version", at + 1, moves.len())));
    }

    /// The bot never rolls out from the true state: at every difficulty and
    /// play-style its search samples worlds from what its seat can see.
    #[test]
    fn the_bot_searches_sampled_worlds() {
        let reg = leaked_catalog();
        let decks = vec![arcana_ai::deckeval::sample_deck(reg, 3), arcana_ai::deckeval::sample_deck(reg, 9)];
        for difficulty in [Difficulty::Easy, Difficulty::Normal, Difficulty::Hard] {
            for style in [Playstyle::Aggressive, Playstyle::Balanced, Playstyle::Controlling] {
                assert!(GameCore::bot_policy(7, difficulty, style, decks.clone()).is_sampled(),
                    "{difficulty:?} {style:?} rolls out from the true state");
            }
        }
    }

    /// The suggestions panel ranks from worlds sampled from the seat's view,
    /// with the session's decklists in seat order: at a mid-game decision its
    /// lines are exactly a sampled policy's ranking at the panel's seed and
    /// budget, and not the true-state ranking, which sees the opponent's hand.
    /// With the decklists misordered, `determinize`'s consistency check fails
    /// at this decision (the visible cards are not in the wrong lists).
    /// The decision is the first of turn 6 with three choices: since A1.5ce,
    /// with mana pools emptying as each step ends, the two rankings agree at
    /// the turn-3 decision this test used before.
    #[test]
    fn suggestions_rank_from_sampled_worlds() {
        let reg = leaked_catalog();
        let (human, opponent) = (arcana_ai::deckeval::sample_deck(reg, 3), arcana_ai::deckeval::sample_deck(reg, 9));
        let mut core = GameCore::new_with_decks(reg, 5, human.clone(), opponent.clone());
        let mut cur = core.snapshot();
        for _ in 0..200 {
            if cur.view.game_over.is_some() || (cur.view.turn >= 6 && cur.view.legal.len() >= 3) {
                break;
            }
            let idx = cur.view.legal.iter()
                .position(|a| a.label != "Concede" && a.label != "Mulligan (draw a new hand)")
                .unwrap_or(0);
            cur = core.apply_index(idx).expect("a legal index always applies");
        }
        assert!(cur.view.game_over.is_none() && cur.view.turn >= 6 && core.legal.len() >= 3,
            "the game reaches a mid-game decision");
        let state = core.session.state().clone();
        let legal = core.legal.clone();
        let lines = |ranked: Vec<arcana_ai::search::ScoredAction>| -> Vec<(usize, u32)> {
            ranked.iter().map(|s| (s.index, s.value.to_bits())).collect()
        };
        for (deep, (rollouts, cap, candidates)) in [(false, (8, 30, 12)), (true, (20, 40, 16))] {
            let panel: Vec<(usize, u32)> = core.suggest(deep).iter()
                .map(|s| (s.index, s.value.to_bits())).collect();
            let sampled = |decks: Vec<DeckList>| lines(ValueMcPolicy::sampled_with_budget(
                Box::new(MaterialValue), SUGGEST_SEED, rollouts, cap, candidates, decks)
                .rank_actions(&state, reg, HUMAN, &legal));
            assert_eq!(panel, sampled(vec![human.clone(), opponent.clone()]), "deep {deep}");
            let truth = lines(ValueMcPolicy::with_budget(
                Box::new(MaterialValue), SUGGEST_SEED, rollouts, cap, candidates)
                .rank_actions(&state, reg, HUMAN, &legal));
            assert_ne!(panel, truth, "deep {deep}: the panel matches the true-state ranking");
        }
    }

    /// A1.5ci: a play row of the suggestion panel applies its whole plan. On
    /// the first decision with a play among the panel's lines, the row reads
    /// as its cast, its index is past the legal list, and `apply_plan` taps
    /// and casts: the record gains exactly the plan's actions and the cast
    /// leaves the hand. Applied again, the stale plan is refused and nothing
    /// changes; an action from another position is refused at step 0.
    #[test]
    fn a_suggested_play_applies_its_whole_plan() {
        let reg = leaked_catalog();
        let (human, opponent) = (arcana_ai::deckeval::sample_deck(reg, 3), arcana_ai::deckeval::sample_deck(reg, 9));
        let mut core = GameCore::new_with_decks(reg, 5, human, opponent);
        let mut cur = core.snapshot();
        let mut found = None;
        for _ in 0..400 {
            if cur.view.game_over.is_some() { break; }
            let lines = core.suggest(false);
            if let Some(l) = lines.into_iter().find(|l| l.plan.is_some()) {
                found = Some(l);
                break;
            }
            // Keep, play a land when one is offered, else pass.
            let legal = &core.legal;
            let idx = legal.iter().position(|a| matches!(a, Action::PlayLand { .. }))
                .or_else(|| legal.iter().position(|a| matches!(a, Action::MulliganKeep | Action::PassPriority)))
                .or_else(|| cur.view.legal.iter()
                    .position(|a| a.label != "Concede" && a.label != "Mulligan (draw a new hand)"))
                .unwrap_or(0);
            cur = core.apply_index(idx).expect("a legal index always applies");
        }
        let line = found.expect("the panel offers a play");
        let plan = line.plan.clone().unwrap();
        assert!(line.index >= core.legal.len() && plan.len() >= 2);
        let state = core.session.state().clone();
        let cast = plan.last().unwrap();
        assert_eq!(line.label, arcana_core::render::render_action(cast, &state, reg));
        assert!(plan[..plan.len() - 1].iter()
            .all(|a| arcana_core::legal_actions::is_mana_activation(&state, a, reg)));
        let card = match cast {
            Action::CastSpell { object_id, .. } => Some(*object_id),
            _ => None,
        };
        let before = core.record().actions.len();
        assert!(matches!(core.apply_index(line.index), Err(ApplyError::OutOfRange { .. })),
            "a play's index is not an action index");
        core.apply_plan(&plan).expect("the play applies");
        assert_eq!(&core.record().actions[before..before + plan.len()], &plan[..],
            "the record gains the plan's actions, in order");
        let id = card.expect("the play is a cast");
        assert!(core.session.state().objects.get(id)
            .is_none_or(|o| o.zone != arcana_core::zones::Zone::Hand(HUMAN)), "the card was cast");
        let after = core.record().actions.len();
        assert_eq!(core.awaiting, Some(HUMAN), "the caster holds priority after the cast");
        assert!(matches!(core.apply_plan(&plan), Err(ApplyError::StalePlan { step: 0 })));
        assert_eq!(core.record().actions.len(), after, "a stale plan applies nothing");
    }
}
