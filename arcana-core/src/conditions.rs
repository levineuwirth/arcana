// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Intervening-if condition prelude (CR 603.4).
//!
//! A small, **total, panic-free, read-only** set of boolean predicates
//! for [`crate::triggers::InterveningIfFn`] bodies — the sibling of
//! [`crate::script`] (which returns resolution-time *amounts*; these
//! return the *bool* a trigger's `intervening_if` needs).
//!
//! A generated card wires an intervening-if by writing a tiny named
//! `fn(&GameState, ObjectId, PlayerId, &CardRegistry) -> bool` (state,
//! source, controller, registry — the registry trailing, matching
//! [`crate::triggers::EffectFn`]) that calls one of these, then setting
//! `intervening_if: Some(that_fn)` on its [`crate::triggers::TriggeredAbilityDef`]:
//!
//! ```ignore
//! fn if_control_three_artifacts(s: &GameState, _src: ObjectId, you: PlayerId, _reg: &CardRegistry) -> bool {
//!     conditions::you_control_at_least(
//!         s, you,
//!         &ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..Default::default() },
//!         3,
//!     )
//! }
//! ```
//!
//! Conditions that name a SUBTYPE ("if you control two or more Gates",
//! "if you control a Chandra planeswalker") need the registry's interner
//! to resolve the name to a [`crate::types::SmallString`] id — that's
//! why the predicate receives `&CardRegistry`. Use
//! [`you_control_subtype`] / [`you_control_subtype_at_least`], which do
//! the lookup (and answer `false` for a never-interned name, since you
//! can't control a permanent of a subtype no card has introduced):
//!
//! ```ignore
//! fn if_two_or_more_gates(s: &GameState, _src: ObjectId, you: PlayerId, reg: &CardRegistry) -> bool {
//!     conditions::you_control_subtype_at_least(s, reg, you, "Gate", 2)
//! }
//! ```
//!
//! Same defensive contract as [`crate::script`]: an invalid player or
//! missing object yields the neutral answer (`false` / `0`), never a
//! panic.

use crate::objects::ObjectId;
use crate::registry::CardRegistry;
use crate::state::GameState;
use crate::targets::{ControllerConstraint, ObjectFilter};
use crate::types::{CounterKind, PlayerId};
use crate::zones::Zone;

fn valid(state: &GameState, p: PlayerId) -> bool {
    p < state.num_players()
}

/// Battlefield permanents **`you` control** matching `filter`. The
/// filter's [`crate::targets::ControllerConstraint::You`] (if any)
/// resolves against `you`; the count is additionally hard-scoped to
/// `you`'s permanents so a plain `ObjectFilter::creature()` already
/// means "creatures you control".
fn count_you_control(state: &GameState, you: PlayerId, filter: &ObjectFilter) -> u32 {
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == you && filter.matches(o, state, you))
        .count() as u32
}

/// "if you control N or more [filter]" (metalcraft, threshold-style).
pub fn you_control_at_least(
    state: &GameState,
    you: PlayerId,
    filter: &ObjectFilter,
    n: u32,
) -> bool {
    count_you_control(state, you, filter) >= n
}

/// "if you control N or fewer [filter]".
pub fn you_control_at_most(
    state: &GameState,
    you: PlayerId,
    filter: &ObjectFilter,
    n: u32,
) -> bool {
    count_you_control(state, you, filter) <= n
}

/// "if you control ANOTHER [filter]", "N or more OTHER [filter]": the
/// ability's `source` does not count. Leave it out here and not by asking for
/// one more, because an intervening "if" is checked again on resolution, when
/// the source may be gone (CR 603.4).
pub fn you_control_others_at_least(
    state: &GameState,
    source: ObjectId,
    you: PlayerId,
    filter: &ObjectFilter,
    n: u32,
) -> bool {
    count_you_control_besides(state, source, you, filter) >= n
}

/// "if you control NO OTHER [filter]". See [`you_control_others_at_least`].
pub fn you_control_no_other(
    state: &GameState,
    source: ObjectId,
    you: PlayerId,
    filter: &ObjectFilter,
) -> bool {
    count_you_control_besides(state, source, you, filter) == 0
}

fn count_you_control_besides(
    state: &GameState,
    source: ObjectId,
    you: PlayerId,
    filter: &ObjectFilter,
) -> u32 {
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.id != source && o.controller == you && filter.matches_with_source(o, state, source, you))
        .count() as u32
}

/// "if you control a/an [filter]" (one or more).
pub fn you_control_a(state: &GameState, you: PlayerId, filter: &ObjectFilter) -> bool {
    count_you_control(state, you, filter) >= 1
}

/// "if an opponent controls a/an [filter]" — any battlefield permanent
/// controlled by a player other than `you` that matches. The filter's
/// controller constraints (if any) still resolve against `you` as the
/// source controller, consistent with [`you_control_a`].
pub fn an_opponent_controls_a(state: &GameState, you: PlayerId, filter: &ObjectFilter) -> bool {
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .any(|o| o.controller != you && filter.matches(o, state, you))
}

/// "if an opponent controls more [filter] than you": some one opponent has
/// more of them than `you` do, not the opponents together. The filter says
/// what is counted, without a controller.
pub fn an_opponent_controls_more(state: &GameState, you: PlayerId, filter: &ObjectFilter) -> bool {
    crate::script::opponents(state, you).into_iter()
        .any(|p| player_controls_more(state, p, you, filter))
}

/// "if that player controls more [filter] than you". In "at the beginning of
/// each opponent's end step", that player is the active one.
pub fn player_controls_more(
    state: &GameState, player: PlayerId, you: PlayerId, filter: &ObjectFilter,
) -> bool {
    count_you_control(state, player, filter) > count_you_control(state, you, filter)
}

/// "if an opponent has more life than you".
pub fn an_opponent_has_more_life(state: &GameState, you: PlayerId) -> bool {
    crate::script::opponents(state, you).into_iter()
        .any(|p| crate::script::life(state, p) > crate::script::life(state, you))
}

/// Coven — "if you control three or more creatures with different powers":
/// three different powers among them, whatever else shares one.
pub fn coven(state: &GameState, you: PlayerId) -> bool {
    your_creature_powers(state, you).collect::<std::collections::BTreeSet<_>>().len() >= 3
}

/// Formidable — "if creatures you control have total power 8 or greater". A
/// negative power counts against the total (CR 107.1b).
pub fn formidable(state: &GameState, you: PlayerId) -> bool {
    your_creature_powers(state, you).sum::<i32>() >= 8
}

fn your_creature_powers(state: &GameState, you: PlayerId) -> impl Iterator<Item = i32> + '_ {
    state.objects.objects_in_zone(Zone::Battlefield)
        .filter(move |o| o.controller == you && ObjectFilter::creature().matches(o, state, you))
        .map(|o| crate::script::power_of(state, o.id))
}

/// "if a/an [filter] is on the battlefield" — battlefield-wide,
/// regardless of controller (any controller constraint inside the
/// filter still resolves against `you`). Pair with
/// [`crate::targets::ObjectFilter::attacking_only`]-style combat
/// builders for "if a Rat is attacking"-shaped conditions.
pub fn a_permanent_matches(state: &GameState, you: PlayerId, filter: &ObjectFilter) -> bool {
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .any(|o| filter.matches(o, state, you))
}

// --- This-turn event history (Boast / morbid / bloodthirst-adjacent) --
// Thin wrappers over the `script::*_this_turn` event-log scanners.

/// Boast and friends — "activate only if this creature attacked this
/// turn" / intervening-if "if ~ attacked this turn".
pub fn source_attacked_this_turn(state: &GameState, source: ObjectId) -> bool {
    crate::script::creature_attacked_this_turn(state, source)
}

/// "if you attacked this turn" (any creature you control was declared
/// as an attacker).
pub fn you_attacked_this_turn(state: &GameState, you: PlayerId) -> bool {
    crate::script::player_attacked_this_turn(state, you)
}

/// "if this creature attacked or blocked this combat" (the Clockwork
/// creatures): declared as an attacker or a blocker in the combat that is
/// going on. Still true once it has been removed from combat; false in a
/// later combat of the same turn it sat out, and for a creature put onto
/// the battlefield attacking or blocking (CR 508.4, 509.4).
pub fn source_attacked_or_blocked_this_combat(state: &GameState, source: ObjectId) -> bool {
    state.attacked_this_combat(source) || state.blocked_this_combat(source)
}

/// "if this creature attacked this combat".
pub fn source_attacked_this_combat(state: &GameState, source: ObjectId) -> bool {
    state.attacked_this_combat(source)
}

/// How many creatures other than `source` were declared as attackers in the
/// combat that is going on ("if ~ and at least two other creatures attacked
/// this combat").
pub fn others_attacked_this_combat(state: &GameState, source: ObjectId) -> usize {
    state.attackers_declared_this_combat().iter().filter(|id| **id != source).count()
}

/// Morbid — "if a creature died this turn" (any controller).
pub fn a_creature_died_this_turn(state: &GameState) -> bool {
    crate::script::creatures_died_this_turn(state) >= 1
}

/// "if an opponent lost life this turn" — the MID/VOW Vampire gate.
/// Life lost includes damage dealt to the player (CR 120.3).
pub fn an_opponent_lost_life_this_turn(state: &GameState, you: PlayerId) -> bool {
    (0..state.num_players())
        .any(|p| p != you && crate::script::life_lost_this_turn(state, p) >= 1)
}

/// "if an opponent lost N or more life this turn": some one opponent did.
/// Life they gained does not make up for it.
pub fn an_opponent_lost_life_at_least(state: &GameState, you: PlayerId, n: u32) -> bool {
    crate::script::opponents(state, you).into_iter()
        .any(|p| crate::script::life_lost_this_turn(state, p) >= n)
}

/// "if you gained life this turn".
pub fn you_gained_life_this_turn(state: &GameState, you: PlayerId) -> bool {
    crate::script::life_gained_this_turn(state, you) >= 1
}

/// "if you gained N or more life this turn". Life lost does not count
/// against it.
pub fn you_gained_life_at_least(state: &GameState, you: PlayerId, n: u32) -> bool {
    crate::script::life_gained_this_turn(state, you) >= n
}

/// "if N or more damage was dealt to [this permanent] this turn", or to it
/// before it left.
pub fn source_was_dealt_damage_at_least(state: &GameState, source: ObjectId, n: u32) -> bool {
    crate::script::damage_dealt_to_this_turn(state, source) >= n
}

/// "if [this permanent] dealt damage to an opponent this turn", combat damage
/// or not.
pub fn source_damaged_an_opponent_this_turn(
    state: &GameState, source: ObjectId, you: PlayerId,
) -> bool {
    crate::script::opponents(state, you).into_iter()
        .any(|p| crate::script::dealt_damage_to_player_this_turn(state, source, p))
}

/// "if you've cast a/an [filter] spell this turn" — e.g. noncreature:
/// `ObjectFilter::new().without_types(TypeLine::CREATURE.into())`.
/// The filter is matched against the spell as it was cast; only `you`
/// count as its caster.
pub fn you_cast_matching_this_turn(
    state: &GameState,
    you: PlayerId,
    filter: &ObjectFilter,
) -> bool {
    crate::script::spells_cast_this_turn(state, filter, you) >= 1
}

/// "if a [filter] entered the battlefield this turn" — e.g. "a
/// creature entered under your control this turn" =
/// `ObjectFilter::creature().controlled_by(ControllerConstraint::You)`.
pub fn entered_this_turn(state: &GameState, you: PlayerId, filter: &ObjectFilter) -> bool {
    crate::script::entered_this_turn_matching(state, filter, you) >= 1
}

/// "if you control N or more permanents with subtype `subtype`" — the
/// name is resolved to its [`crate::types::SmallString`] id via the
/// registry's interner (subtype ids are dynamic, so an intervening-if
/// `fn` can't bake one in; it gets `&CardRegistry` for exactly this).
/// A name that was never interned can't be on any permanent, so the
/// answer is `false` (you control zero) rather than a panic. Matches
/// any card type — "Gate" only appears on lands, "Chandra" only on
/// planeswalkers, so a bare subtype check is sufficient; combine with a
/// type filter manually if a subtype is shared across types.
pub fn you_control_subtype_at_least(
    state: &GameState,
    reg: &CardRegistry,
    you: PlayerId,
    subtype: &str,
    n: u32,
) -> bool {
    match reg.interner().lookup(subtype) {
        Some(sym) => {
            count_you_control(state, you, &ObjectFilter::new().with_subtype_sym(sym)) >= n
        }
        None => false,
    }
}

/// "if you control a/an [subtype]" (one or more) — see
/// [`you_control_subtype_at_least`].
pub fn you_control_subtype(
    state: &GameState,
    reg: &CardRegistry,
    you: PlayerId,
    subtype: &str,
) -> bool {
    you_control_subtype_at_least(state, reg, you, subtype, 1)
}

/// "if you have N or more life".
pub fn life_at_least(state: &GameState, you: PlayerId, n: i32) -> bool {
    valid(state, you) && state.player(you).life >= n
}

/// "if you have N or less life".
pub fn life_at_most(state: &GameState, you: PlayerId, n: i32) -> bool {
    valid(state, you) && state.player(you).life <= n
}

/// "if you have N or more cards in hand".
pub fn hand_at_least(state: &GameState, you: PlayerId, n: u32) -> bool {
    crate::script::hand_size(state, you) >= n
}

/// "if you have no cards in hand" (hellbent).
pub fn hand_empty(state: &GameState, you: PlayerId) -> bool {
    crate::script::hand_size(state, you) == 0
}

/// "if there are N or more cards in your graveyard" (threshold).
pub fn graveyard_at_least(state: &GameState, you: PlayerId, n: u32) -> bool {
    crate::script::graveyard_size(state, you) >= n
}

/// "if there are N or more [filter] cards in your graveyard" — the
/// filtered sibling of [`graveyard_at_least`] ("three or more creature
/// cards", "three or more instant and/or sorcery cards", "six or more
/// permanent cards"). Build the filter from the card types the clause
/// names; a "permanent card" is any of artifact/creature/enchantment/
/// land/planeswalker/battle, expressed with `with_types_any`.
pub fn graveyard_matching_at_least(
    state: &GameState,
    you: PlayerId,
    filter: &ObjectFilter,
    n: u32,
) -> bool {
    crate::script::graveyard_matching(state, filter, you, you) >= n
}

/// "if there is a [filter] card in your graveyard" (one or more).
pub fn graveyard_has(state: &GameState, you: PlayerId, filter: &ObjectFilter) -> bool {
    graveyard_matching_at_least(state, you, filter, 1)
}

/// "if there are N or more cards with subtype `subtype` in your
/// graveyard" — resolves the name via the registry interner (the
/// graveyard sibling of [`you_control_subtype_at_least`]; `false` for a
/// never-interned name). For "an Elf card", "a Lesson card", "a Desert
/// card in your graveyard".
pub fn graveyard_subtype_at_least(
    state: &GameState,
    reg: &CardRegistry,
    you: PlayerId,
    subtype: &str,
    n: u32,
) -> bool {
    match reg.interner().lookup(subtype) {
        Some(sym) => crate::script::graveyard_matching(
            state,
            &ObjectFilter::new().with_subtype_sym(sym),
            you,
            you,
        ) >= n,
        None => false,
    }
}

/// "if there is a [subtype] card in your graveyard" — see
/// [`graveyard_subtype_at_least`].
pub fn graveyard_has_subtype(
    state: &GameState,
    reg: &CardRegistry,
    you: PlayerId,
    subtype: &str,
) -> bool {
    graveyard_subtype_at_least(state, reg, you, subtype, 1)
}

/// CR 702.84 — the number of distinct CARD TYPES among cards in your
/// graveyard (artifact, battle, creature, enchantment, instant, kindred,
/// land, planeswalker, sorcery). The raw count behind [`delirium`].
pub fn graveyard_card_type_count(state: &GameState, you: PlayerId) -> u32 {
    if !valid(state, you) {
        return 0;
    }
    // A token is not a card (CR 111.6): one that is here until state-based
    // actions remove it is not counted.
    let union = state
        .objects
        .objects_in_zone(Zone::Graveyard(you))
        .filter(|o| !o.is_token)
        .fold(0u16, |acc, o| acc | o.characteristics.types.0);
    crate::types::TypeLine(union).card_type_count()
}

/// "if there are four or more card types among cards in your graveyard"
/// (delirium).
pub fn delirium(state: &GameState, you: PlayerId) -> bool {
    graveyard_card_type_count(state, you) >= 4
}

/// "if an opponent has N or more cards in their graveyard" — true if ANY
/// player other than `you` meets the threshold.
pub fn an_opponent_graveyard_at_least(state: &GameState, you: PlayerId, n: u32) -> bool {
    (0..state.num_players()).any(|p| p != you && crate::script::graveyard_size(state, p) >= n)
}

/// "if [this permanent]'s power is N or greater" — reads the source's
/// current power after the layer system ("activate only if this
/// creature's power is 4 or greater"), or its power as it last existed on
/// the battlefield. One with no power reads as 0.
pub fn source_power_at_least(state: &GameState, source: ObjectId, n: i32) -> bool {
    crate::script::last_known_power(state, source).unwrap_or(0) >= n
}

/// "Activate only during your turn, before attackers are declared"
/// (CR 602.5e timing window — the Portal/PTK tap-creature cycle, Loyal
/// Retainers, Norwood Priestess). True while it is `you`r turn AND the
/// turn has not yet reached the declare-attackers step: any beginning
/// step, first main, or begin-combat qualifies; declare-attackers
/// onward (and the post-combat phases) do not. Extra combat phases are
/// treated like the first — once any declare-attackers step has begun,
/// the window stays shut for the rest of the turn.
pub fn your_turn_before_attackers(state: &GameState, you: PlayerId) -> bool {
    use crate::turn::{Phase, Step};
    if state.active_player() != you { return false; }
    match state.turn.phase {
        Phase::Beginning | Phase::PreCombatMain => true,
        Phase::Combat => state.turn.step == Step::BeginCombat,
        Phase::PostCombatMain | Phase::Ending => false,
    }
}

/// "if you control a creature" — Worship's classic replacement gate;
/// shaped to drop straight into
/// [`crate::replacement::ReplacementEffect::state_gate`].
pub fn controls_a_creature(state: &GameState, _source: ObjectId, you: PlayerId) -> bool {
    state.objects.iter().any(|o|
        o.zone.is_battlefield() && o.controller == you && state.is_creature_now(o.id))
}

/// "during your turn" — Personal Sanctuary's gate; same state_gate
/// shape.
pub fn is_your_turn(state: &GameState, _source: ObjectId, you: PlayerId) -> bool {
    state.active_player() == you
}

/// "if [this permanent] has a [kind] counter on it" (≥1). Uses the
/// ability's `source`, which is why intervening-if fns receive it. A source
/// that has left is read as it last existed ("if it HAD a counter on it").
pub fn source_has_counter(state: &GameState, source: ObjectId, kind: CounterKind) -> bool {
    state
        .object_or_lki(source)
        .is_some_and(|o| o.count_counters(kind) > 0)
}

/// "if [this permanent] has N or more [kind] counters on it".
pub fn source_counters_at_least(
    state: &GameState,
    source: ObjectId,
    kind: CounterKind,
    n: u32,
) -> bool {
    state
        .object_or_lki(source)
        .is_some_and(|o| o.count_counters(kind) >= n)
}

/// "if [this creature] is renowned" (CR 702.112b), or was as it left.
pub fn source_is_renowned(state: &GameState, source: ObjectId) -> bool {
    state.object_or_lki(source).is_some_and(|o| o.status.renowned)
}

/// "if another creature entered the battlefield under your control this turn":
/// one matching `filter` that is not the ability's `source`.
pub fn another_entered_this_turn(state: &GameState, source: ObjectId, you: PlayerId, filter: &ObjectFilter) -> bool {
    let yours = filter.clone().controlled_by(ControllerConstraint::You);
    entered_this_turn(state, you, &ObjectFilter { not_object: Some(source), ..yours })
}

/// "unless it came under your control this turn": did [this permanent] enter,
/// or change controller, this turn?
pub fn source_came_under_your_control_this_turn(state: &GameState, source: ObjectId) -> bool {
    crate::script::entered_battlefield_this_turn(state, source)
        || crate::script::this_turn_events(state).iter().any(|ev| matches!(ev,
            crate::events::GameEvent::ControlChanged { object_id, .. } if *object_id == source))
}

/// Void: "if a nonland permanent left the battlefield this turn or a spell
/// was warped this turn". No spell can be cast for its warp cost yet, so the
/// second half has nothing to ask; a record of that belongs here.
pub fn void(state: &GameState) -> bool {
    let nonland = ObjectFilter::permanent().without_types(crate::types::TypeLine::LAND.into());
    crate::script::left_battlefield_this_turn_matching(state, &nonland, 0) > 0
}

/// "if a player lost N or more life this turn": one player lost that much.
pub fn a_player_lost_life_at_least(state: &GameState, n: u32) -> bool {
    (0..state.num_players()).any(|p| crate::script::life_lost_this_turn(state, p) >= n)
}

/// "if you lost life last turn".
pub fn you_lost_life_last_turn(state: &GameState, you: PlayerId) -> bool {
    crate::script::life_lost_last_turn(state, you) > 0
}

/// "if an opponent lost life last turn".
pub fn an_opponent_lost_life_last_turn(state: &GameState, you: PlayerId) -> bool {
    crate::script::opponents(state, you).into_iter().any(|p| crate::script::life_lost_last_turn(state, p) > 0)
}

/// "if an opponent was dealt N or more damage this turn".
pub fn an_opponent_was_dealt_damage_at_least(state: &GameState, you: PlayerId, n: u32) -> bool {
    crate::script::opponents(state, you).into_iter()
        .any(|p| crate::script::damage_dealt_to_player_this_turn(state, p) >= n)
}

/// Corrupted: "if an opponent has N or more poison counters".
pub fn an_opponent_has_poison(state: &GameState, you: PlayerId, n: u32) -> bool {
    crate::script::opponents(state, you).into_iter().any(|p| state.player(p).poison_counters >= n)
}

/// "if a card left your graveyard this turn".
pub fn a_card_left_your_graveyard(state: &GameState, you: PlayerId) -> bool {
    crate::script::cards_left_graveyard_this_turn(state, you) > 0
}

/// "if you've completed a dungeon" (CR 309.7).
pub fn you_have_completed_a_dungeon(state: &GameState, you: PlayerId) -> bool {
    valid(state, you) && state.player(you).dungeons_completed > 0
}

/// Pack tactics: "if you attacked with creatures with total power 6 or greater
/// this combat". It is about the attack as it was declared, so ask it only as
/// the ability triggers
/// ([`with_trigger_time_condition`](crate::registry::CardDefinition::with_trigger_time_condition)).
pub fn pack_tactics(state: &GameState) -> bool {
    state.attackers_declared_this_combat().iter().map(|&id| crate::script::power_of(state, id)).sum::<i32>() >= 6
}

/// "if it's attacking the player with the most life or tied for most life".
pub fn source_attacks_the_player_with_the_most_life(state: &GameState, source: ObjectId) -> bool {
    state.combat.as_ref().and_then(|c| c.attacker(source)).is_some_and(|a|
        a.defending_planeswalker.is_none() && crate::script::has_the_most_life(state, a.defending_player))
}

/// Is [this creature] blocking, or was it as it left the battlefield?
pub fn source_is_blocking(state: &GameState, source: ObjectId) -> bool {
    match state.turn_history.left_combat.get(&source) {
        Some(left) => left.blocking,
        None => state.combat.as_ref().is_some_and(|c| c.is_blocker(source)),
    }
}

/// "if it was attacking or blocking alone" (CR 506.5), of a creature that has
/// left the battlefield.
pub fn was_attacking_or_blocking_alone(state: &GameState, id: ObjectId) -> bool {
    state.turn_history.left_combat.get(&id).is_some_and(|left| left.alone)
}

/// "if it was kicked" (CR 702.33d), asked of a permanent about the spell it
/// was, or of a spell. It has the shape of an
/// [`intervening_if`](crate::triggers::TriggeredAbilityDef::intervening_if),
/// so a card can name it there.
pub fn it_was_kicked(state: &GameState, source: ObjectId, _: PlayerId, _: &CardRegistry) -> bool {
    state.spell_was_kicked(source)
}

/// "if [this permanent] is tapped", or was as it left.
pub fn source_is_tapped(state: &GameState, source: ObjectId) -> bool {
    state.object_or_lki(source).is_some_and(|o| o.is_tapped())
}

/// "if [this permanent] is untapped", or was as it left.
pub fn source_is_untapped(state: &GameState, source: ObjectId) -> bool {
    state.object_or_lki(source).is_some_and(|o| !o.is_tapped())
}

/// "if no spells were cast last turn" — the werewolf front→back
/// transform trigger (Innistrad day/night precursor; CR 726.4 day→night).
pub fn no_spells_cast_last_turn(state: &GameState) -> bool {
    crate::script::spells_cast_last_turn_total(state) == 0
}

/// "if a player cast two or more spells last turn" — the werewolf
/// back→front transform trigger (CR 726.4 night→day).
pub fn a_player_cast_two_or_more_last_turn(state: &GameState) -> bool {
    crate::script::max_spells_by_a_player_last_turn(state) >= 2
}

/// CR 726 — "if it's day".
pub fn it_is_day(state: &GameState) -> bool {
    state.day_night == crate::turn::DayNight::Day
}

/// CR 726 — "if it's night".
pub fn it_is_night(state: &GameState) -> bool {
    state.day_night == crate::turn::DayNight::Night
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::{Characteristics, GameObject};
    use crate::types::{PtValue, TypeLine};

    fn put(s: &mut GameState, owner: PlayerId, chars: Characteristics) -> ObjectId {
        let id = s.allocate_object_id();
        let mut o = GameObject::new(id, owner, Zone::Battlefield, 0, chars);
        o.controller = owner;
        s.objects.insert(o);
        id
    }
    fn artifact() -> Characteristics {
        Characteristics { types: TypeLine::ARTIFACT.into(), ..Default::default() }
    }
    fn creature(p: i32, t: i32) -> Characteristics {
        Characteristics {
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        }
    }

    #[test]
    fn your_turn_before_attackers_window() {
        use crate::turn::{Phase, Step};
        let mut s = GameState::new(2, 0);
        // Player 0's turn, upkeep: open for 0, shut for 1.
        s.turn.phase = Phase::Beginning;
        s.turn.step = Step::Upkeep;
        assert!( your_turn_before_attackers(&s, 0));
        assert!(!your_turn_before_attackers(&s, 1));
        // First main: open.
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        assert!(your_turn_before_attackers(&s, 0));
        // Begin combat: still open (attackers not yet declared).
        s.turn.phase = Phase::Combat;
        s.turn.step = Step::BeginCombat;
        assert!(your_turn_before_attackers(&s, 0));
        // Declare attackers onward: shut.
        s.turn.step = Step::DeclareAttackers;
        assert!(!your_turn_before_attackers(&s, 0));
        s.turn.phase = Phase::PostCombatMain;
        s.turn.step = Step::Main;
        assert!(!your_turn_before_attackers(&s, 0));
    }

    #[test]
    fn you_control_counts_only_your_permanents() {
        let mut s = GameState::new(2, 0);
        put(&mut s, 0, artifact());
        put(&mut s, 0, artifact());
        put(&mut s, 1, artifact()); // opponent's — must not count
        let f = ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..Default::default() };
        assert!(you_control_at_least(&s, 0, &f, 2));
        assert!(!you_control_at_least(&s, 0, &f, 3));
        assert!(you_control_at_most(&s, 0, &f, 2));
        assert!(you_control_a(&s, 0, &f));
        assert!(!you_control_a(&s, 1, &ObjectFilter::creature()));
    }

    #[test]
    fn life_and_hand_predicates_are_total() {
        let mut s = GameState::new(2, 0);
        // default starting life is 20.
        assert!(life_at_least(&s, 0, 20));
        assert!(life_at_most(&s, 0, 20));
        assert!(!life_at_most(&s, 0, 19));
        assert!(hand_empty(&s, 0));
        assert!(!hand_at_least(&s, 0, 1));
        // invalid player → neutral (false), no panic.
        assert!(!life_at_least(&s, 99, 1));
        let _ = put(&mut s, 0, creature(1, 1));
    }

    #[test]
    fn last_turn_spell_predicates_and_day_night_transition() {
        use crate::events::GameEvent;
        use crate::targets::TargetSelection;
        use crate::turn::DayNight;
        let mut s = GameState::new(2, 0);
        let cast = |c: PlayerId| GameEvent::SpellCast {
            object_id: 1, card_id: 1, controller: c, targets: TargetSelection::new(),
            mana_spent: 0,
        };
        // Last turn: player 0 cast two spells.
        s.prev_turn_event_log_start = s.event_log.len();
        s.event_log.push(cast(0));
        s.event_log.push(cast(0));
        s.turn_event_log_start = s.event_log.len();
        assert!(!no_spells_cast_last_turn(&s));
        assert!(a_player_cast_two_or_more_last_turn(&s));
        // Night + a player cast 2+ last turn → becomes day (CR 726.4).
        s.day_night = DayNight::Night;
        s.apply_day_night_transition();
        assert_eq!(s.day_night, DayNight::Day);
        assert!(it_is_day(&s) && !it_is_night(&s));

        // A turn with no spells (empty last-turn slice).
        s.prev_turn_event_log_start = s.event_log.len();
        s.turn_event_log_start = s.event_log.len();
        assert!(no_spells_cast_last_turn(&s));
        assert!(!a_player_cast_two_or_more_last_turn(&s));
        // Day + no spells last turn → becomes night.
        s.day_night = DayNight::Day;
        s.apply_day_night_transition();
        assert_eq!(s.day_night, DayNight::Night);

        // Neither never transitions.
        s.day_night = DayNight::Neither;
        s.apply_day_night_transition();
        assert_eq!(s.day_night, DayNight::Neither);
    }

    #[test]
    fn source_counter_predicates_read_the_source() {
        let mut s = GameState::new(2, 0);
        let c = put(&mut s, 0, creature(1, 1));
        assert!(!source_has_counter(&s, c, CounterKind::PlusOnePlusOne));
        s.objects.get_mut(c).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
        assert!(source_has_counter(&s, c, CounterKind::PlusOnePlusOne));
        assert!(source_counters_at_least(&s, c, CounterKind::PlusOnePlusOne, 2));
        assert!(!source_counters_at_least(&s, c, CounterKind::PlusOnePlusOne, 3));
        // missing object → false, no panic.
        assert!(!source_has_counter(&s, 99999, CounterKind::PlusOnePlusOne));
    }

    #[test]
    fn subtype_predicate_resolves_name_via_interner() {
        use crate::types::{SubtypeSet, TypeLine};
        let mut reg = CardRegistry::new();
        let gate = reg.interner_mut().intern("Gate");
        let gate_land = || {
            let mut subs = SubtypeSet::default();
            subs.0.insert(gate);
            Characteristics { types: TypeLine::LAND.into(), subtypes: subs, ..Default::default() }
        };
        let mut s = GameState::new(2, 0);
        // No Gates yet → false.
        assert!(!you_control_subtype(&s, &reg, 0, "Gate"));
        // Two Gates you control + one the opponent controls.
        put(&mut s, 0, gate_land());
        put(&mut s, 0, gate_land());
        put(&mut s, 1, gate_land()); // opponent's — must not count for you
        assert!(you_control_subtype(&s, &reg, 0, "Gate"));
        assert!(you_control_subtype_at_least(&s, &reg, 0, "Gate", 2));
        assert!(!you_control_subtype_at_least(&s, &reg, 0, "Gate", 3));
        // Opponent controls only one.
        assert!(!you_control_subtype_at_least(&s, &reg, 1, "Gate", 2));
        // A never-interned subtype can't be on any permanent → false, no panic.
        assert!(!you_control_subtype(&s, &reg, 0, "Sliver"));
    }

    #[test]
    fn graveyard_filter_delirium_and_opponent_predicates() {
        use crate::objects::GameObject;
        use crate::types::{SubtypeSet, TypeLine};
        let mut reg = CardRegistry::new();
        let elf = reg.interner_mut().intern("Elf");
        let mut s = GameState::new(2, 0);
        let put_gy = |s: &mut GameState, owner: PlayerId, types: TypeLine, subs: SubtypeSet| {
            let id = s.allocate_object_id();
            let chars = Characteristics { types, subtypes: subs, ..Default::default() };
            let mut o = GameObject::new(id, owner, Zone::Graveyard(owner), 0, chars);
            o.controller = owner;
            s.objects.insert(o);
        };
        let none = SubtypeSet::default();
        let mut elf_sub = SubtypeSet::default();
        elf_sub.0.insert(elf);
        // Your graveyard: 3 creature cards (one an Elf), 1 instant, 1 land.
        put_gy(&mut s, 0, TypeLine::CREATURE.into(), elf_sub);
        put_gy(&mut s, 0, TypeLine::CREATURE.into(), none.clone());
        put_gy(&mut s, 0, TypeLine::CREATURE.into(), none.clone());
        put_gy(&mut s, 0, TypeLine::INSTANT.into(), none.clone());
        put_gy(&mut s, 0, TypeLine::LAND.into(), none.clone());
        let creatures = ObjectFilter::new().with_types(TypeLine::CREATURE.into());
        assert!(graveyard_matching_at_least(&s, 0, &creatures, 3));
        assert!(!graveyard_matching_at_least(&s, 0, &creatures, 4));
        assert!(graveyard_has(&s, 0, &creatures));
        // Subtype-in-graveyard via the interner.
        assert!(graveyard_has_subtype(&s, &reg, 0, "Elf"));
        assert!(!graveyard_has_subtype(&s, &reg, 0, "Goblin"));
        // Delirium: creature + instant + land = 3 types → not yet.
        assert_eq!(graveyard_card_type_count(&s, 0), 3);
        assert!(!delirium(&s, 0));
        put_gy(&mut s, 0, TypeLine::ENCHANTMENT.into(), none.clone());
        assert!(delirium(&s, 0)); // four distinct card types now
        // Opponent graveyard threshold.
        assert!(!an_opponent_graveyard_at_least(&s, 0, 1));
        put_gy(&mut s, 1, TypeLine::SORCERY.into(), none);
        assert!(an_opponent_graveyard_at_least(&s, 0, 1));
        assert!(!an_opponent_graveyard_at_least(&s, 0, 2));
    }

    #[test]
    fn opponent_controls_predicate() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let put = |s: &mut GameState, controller: PlayerId, flying: bool| {
            let id = s.allocate_object_id();
            let mut chars = Characteristics {
                types: TypeLine::CREATURE.into(),
                ..Default::default()
            };
            if flying { chars.keywords.push(KeywordAbility::Flying); }
            let mut o = GameObject::new(id, controller, Zone::Battlefield, 0, chars);
            o.controller = controller;
            s.objects.insert(o);
        };
        let flyers = ObjectFilter::creature().with_keyword(KeywordAbility::Flying);
        // Your own flyer doesn't satisfy "an opponent controls".
        put(&mut s, 0, true);
        assert!(!an_opponent_controls_a(&s, 0, &flyers));
        // An opponent's grounded creature doesn't either.
        put(&mut s, 1, false);
        assert!(!an_opponent_controls_a(&s, 0, &flyers));
        // An opponent's flyer does.
        put(&mut s, 1, true);
        assert!(an_opponent_controls_a(&s, 0, &flyers));
    }

    #[test]
    fn this_turn_event_history_predicates() {
        use crate::combat::DefendingEntity;
        use crate::events::GameEvent;
        let mut s = GameState::new(2, 0);
        let attacker = put(&mut s, 0, creature(2, 2));
        let bystander = put(&mut s, 0, creature(2, 2));

        // Stale history from an earlier turn must NOT count.
        s.event_log.push(GameEvent::CreatureAttacks {
            attacker, defending: DefendingEntity::Player(1),
        });
        s.event_log.push(GameEvent::Dies { object_id: bystander });
        s.event_log.push(GameEvent::LifeLost { player: 1, amount: 3 });
        s.turn_event_log_start = s.event_log.len();

        assert!(!source_attacked_this_turn(&s, attacker));
        assert!(!you_attacked_this_turn(&s, 0));
        assert!(!a_creature_died_this_turn(&s));
        assert!(!an_opponent_lost_life_this_turn(&s, 0));
        assert!(!you_gained_life_this_turn(&s, 0));

        // Live-turn events flip each predicate.
        s.event_log.push(GameEvent::CreatureAttacks {
            attacker, defending: DefendingEntity::Player(1),
        });
        assert!(source_attacked_this_turn(&s, attacker));
        assert!(!source_attacked_this_turn(&s, bystander));
        assert!(you_attacked_this_turn(&s, 0));
        assert!(!you_attacked_this_turn(&s, 1));

        s.event_log.push(GameEvent::Dies { object_id: bystander });
        assert!(a_creature_died_this_turn(&s));

        s.event_log.push(GameEvent::LifeLost { player: 1, amount: 2 });
        assert!(an_opponent_lost_life_this_turn(&s, 0));
        assert!(!an_opponent_lost_life_this_turn(&s, 1)); // p0 lost none

        s.event_log.push(GameEvent::LifeGained { player: 0, amount: 1 });
        assert!(you_gained_life_this_turn(&s, 0));
        assert!(!you_gained_life_this_turn(&s, 1));

        // Entered-this-turn: the EntersBattlefield event marks it.
        let entrant = put(&mut s, 0, creature(1, 1));
        assert!(!entered_this_turn(&s, 0, &ObjectFilter::creature()));
        s.event_log.push(GameEvent::EntersBattlefield {
            object_id: entrant, from_zone: Zone::Hand(0), was_cast: false,
        });
        assert!(entered_this_turn(&s, 0, &ObjectFilter::creature()));
        assert!(crate::script::entered_battlefield_this_turn(&s, entrant));
        assert!(!crate::script::entered_battlefield_this_turn(&s, bystander));

        // Cast-matching: a noncreature (sorcery) stack object cast by p0.
        use crate::objects::GameObject;
        let spell_id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        };
        let mut spell = GameObject::new(spell_id, 0, Zone::Stack, 9, chars);
        spell.controller = 0;
        s.objects.insert(spell);
        let noncreature = ObjectFilter::new()
            .without_types(TypeLine::CREATURE.into());
        assert!(!you_cast_matching_this_turn(&s, 0, &noncreature));
        s.event_log.push(GameEvent::SpellCast {
            object_id: spell_id, card_id: 9, controller: 0,
            targets: crate::targets::TargetSelection::new(),
            mana_spent: 0,
        });
        assert!(you_cast_matching_this_turn(&s, 0, &noncreature));
        assert!(!you_cast_matching_this_turn(&s, 1, &noncreature));
    }

    #[test]
    fn comparisons_with_an_opponent() {
        let mut s = GameState::new(3, 0);
        let lands = ObjectFilter { types: Some(TypeLine::LAND.into()), ..Default::default() };
        let land = || Characteristics { types: TypeLine::LAND.into(), ..Default::default() };
        put(&mut s, 0, land());
        put(&mut s, 1, land());
        put(&mut s, 2, land());
        assert!(!an_opponent_controls_more(&s, 0, &lands), "two opponents with one each");
        put(&mut s, 2, land());
        assert!(an_opponent_controls_more(&s, 0, &lands));
        assert!(!an_opponent_controls_more(&s, 2, &lands));

        assert!(!an_opponent_has_more_life(&s, 0));
        s.player_mut(1).life += 1;
        assert!(an_opponent_has_more_life(&s, 0));
        assert!(!an_opponent_has_more_life(&s, 1));
    }

    #[test]
    fn coven_and_formidable_read_your_creatures() {
        let mut s = GameState::new(2, 0);
        for p in [1, 3, 3] { put(&mut s, 0, creature(p, 3)); }
        put(&mut s, 1, creature(5, 5));
        assert!(!coven(&s, 0), "1, 3 and 3");
        assert!(!formidable(&s, 0), "7");
        put(&mut s, 0, creature(-1, 3));
        assert!(coven(&s, 0));
        put(&mut s, 0, creature(1, 1));
        assert!(!formidable(&s, 0), "8, less one");
        put(&mut s, 0, creature(1, 1));
        assert!(formidable(&s, 0));
    }

    #[test]
    fn damage_and_life_amounts_are_this_turns() {
        use crate::events::{DamageTarget, GameEvent};
        let mut s = GameState::new(2, 0);
        let c = put(&mut s, 0, creature(3, 3));
        let hit = |source, target, amount| GameEvent::DamageDealt { source, target, amount, is_combat: false };
        for turn in 0..2 {
            s.event_log.push(hit(c, DamageTarget::Player(0), 1));
            assert!(!source_damaged_an_opponent_this_turn(&s, c, 0), "its controller is no opponent");
            s.event_log.push(hit(c, DamageTarget::Player(1), 1));
            assert!(source_damaged_an_opponent_this_turn(&s, c, 0));
            s.event_log.push(hit(9999, DamageTarget::Object(c), 2));
            assert!(!source_was_dealt_damage_at_least(&s, c, 4), "turn {turn}");
            s.event_log.push(hit(9999, DamageTarget::Object(c), 2));
            assert!(source_was_dealt_damage_at_least(&s, c, 4));
            s.event_log.push(GameEvent::LifeLost { player: 1, amount: 2 });
            assert!(!an_opponent_lost_life_at_least(&s, 0, 3));
            s.event_log.push(GameEvent::LifeLost { player: 1, amount: 1 });
            assert!(an_opponent_lost_life_at_least(&s, 0, 3));
            assert!(!an_opponent_lost_life_at_least(&s, 1, 1));
            s.event_log.push(GameEvent::LifeGained { player: 0, amount: 3 });
            assert!(you_gained_life_at_least(&s, 0, 3));
            assert!(!you_gained_life_at_least(&s, 0, 4));
            s.turn_event_log_start = s.event_log.len();
        }
    }
}
