// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! CR 603.3b — a player puts the triggered abilities they control on the
//! stack in any order they choose.
//!
//! The queue holds a batch of abilities that triggered together, the active
//! player's first and then each other player's in turn order (CR 101.4).
//! Before the next one goes on the stack, [`choices`] says whether its
//! controller has a real choice, and the engine asks for one pick at a time
//! ([`ChoiceKind::NextTrigger`](crate::actions::ChoiceKind::NextTrigger)).
//! Its mode and targets are chosen as it goes on (CR 603.3c-d), then the
//! rest are looked at again. There is no question once those left are alike.
//! The first option is always the ability at the front of the queue, so an
//! answer of "the first" every time gives the order the engine used before
//! it asked. An ability that triggers meanwhile, as "becomes the target"
//! does when one of these is aimed, is not in the queue: it waits for the
//! next batch.
//!
//! CR 603.3b has a second round, for abilities that trigger on another
//! ability triggering: they go on the stack after all the others, each player
//! in turn order again. No registered card has one, the engine never emits
//! [`GameEvent::AbilityTriggered`], and no
//! [`TriggerCondition`](crate::triggers::TriggerCondition) could read it, so
//! the round is not built (roadmap A1.5lp). A card that needs it has to bring
//! it: its ability would otherwise be ordered with the first round's.

use crate::actions::WaitingTrigger;
use crate::events::GameEvent;
use crate::objects::{Characteristics, GameObject, ObjectId};
use crate::registry::CardRegistry;
use crate::state::GameState;
use crate::triggers::PendingTrigger;
use crate::types::{CounterMap, PlayerId};
use crate::zones::Zone;

/// How many abilities at the front of the queue belong to one player.
pub(crate) fn run(state: &GameState) -> usize {
    let q = &state.pending_trigger_queue;
    q.front().map_or(0, |first| q.iter().take_while(|t| t.controller == first.controller).count())
}

/// The abilities the next player to order theirs can put on the stack now,
/// alike ones listed once, in queue order. One or none: nothing to choose.
pub(crate) fn choices(state: &GameState, registry: &CardRegistry) -> Vec<WaitingTrigger> {
    let q = &state.pending_trigger_queue;
    let mut out: Vec<WaitingTrigger> = Vec::new();
    for (at, t) in q.iter().take(run(state)).enumerate() {
        match out.iter_mut().find(|o| alike(state, registry, &q[o.at[0]], t)) {
            Some(o) => o.at.push(at),
            None => out.push(WaitingTrigger { source: t.source, trigger_id: t.trigger_id, at: vec![at] }),
        }
    }
    out
}

/// Would it make no difference which of `a` and `b` goes on the stack first?
/// They are the same ability, of one source or of two that nothing tells
/// apart, and either the ability cannot read what set it off or the two were
/// set off alike. When in doubt they differ: that costs a question, and the
/// other mistake would hide a choice.
///
/// One thing is given up. Of two alike permanents, the one whose ability went
/// on first has it lower on the stack from then on, and a player who then
/// loses one of the two in response is not asked which. Asking would put the
/// question to everyone with two of the same creature.
fn alike(state: &GameState, registry: &CardRegistry, a: &PendingTrigger, b: &PendingTrigger) -> bool {
    let same_look = |x, y| same_look(state, a.controller, x, y);
    a.trigger_id == b.trigger_id
        && a.effect_override.map(|f| f as usize) == b.effect_override.map(|f| f as usize)
        && a.intervening_if.map(|f| f as usize) == b.intervening_if.map(|f| f as usize)
        && a.targets == b.targets
        && same_look(a.source, b.source)
        && match (a.affected, b.affected) {
            (None, None) => true,
            (Some(x), Some(y)) => same_look(x, y),
            _ => false,
        }
        && (a.trigger_event == b.trigger_event
            || !reads_its_event(state, registry, a)
            || same_happening(&same_look, &a.trigger_event, &b.trigger_event))
}

/// May the ability read what set it off? Yes for anything but a printed
/// ability of a card the catalog says does not
/// ([`CardDefinition::reads_trigger_event`](crate::registry::CardDefinition)).
fn reads_its_event(state: &GameState, registry: &CardRegistry, t: &PendingTrigger) -> bool {
    let Some(def) = state.object_or_lki(t.source).and_then(|o| registry.get(o.card_id)) else { return true };
    t.effect_override.is_some()
        || def.reads_trigger_event
        || !def.triggered_abilities.iter().any(|a| a.id == t.trigger_id)
        || def.trigger_targets.iter().any(|(id, _)| *id == t.trigger_id)
        || def.dynamic_x.iter().any(|(id, _)| *id == t.trigger_id)
}

/// Is `b` what `a` is, but for having happened to other objects that nothing
/// tells apart?
fn same_happening(same_look: &dyn Fn(ObjectId, ObjectId) -> bool, a: &GameEvent, b: &GameEvent) -> bool {
    let (mut a, mut b) = (a.clone(), b.clone());
    let (mut xs, mut ys) = (a.objects_mut(), b.objects_mut());
    if xs.len() != ys.len() || !xs.iter().zip(&ys).all(|(x, y)| same_look(**x, **y)) { return false; }
    for id in xs.iter_mut().chain(ys.iter_mut()) { **id = 0; }
    a == b
}

/// Are `a` and `b` one object, or two that nothing tells apart, as they are
/// or as they last were? `who` is about to be asked, so the answer says
/// nothing of a card they cannot see: two cards the opponent drew are alike
/// whatever they are, and two permanents the opponent has face down are not.
fn same_look(state: &GameState, who: PlayerId, a: ObjectId, b: ObjectId) -> bool {
    if a == b { return true; }
    let (Some(x), Some(y)) = (state.object_or_lki(a), state.object_or_lki(b)) else { return false };
    let hidden = (unseen(state, who, x), unseen(state, who, y));
    if hidden.0 || hidden.1 { return hidden.0 && hidden.1 && x.zone == y.zone; }
    let masked = |o: &GameObject| o.status.face_down && o.controller != who;
    if masked(x) || masked(y) { return false; }
    // Nothing is left out but the id, the timestamp and the ids of printed
    // abilities: a new field has to be placed here.
    let GameObject {
        id: _, timestamp: _, abilities: _,
        owner, controller, base_controller, zone, card_id, characteristics, counters, attachments, attached_to,
        damage_marked, has_deathtouch_damage, status, madness_pending, linked_exile_source, exiled_with,
        exerted_by, is_commander, visible_face, default_face_characteristics, back_face_characteristics,
        is_token, is_spell_copy, commodity, adventure_exile_pending, play_from_exile,
        intrinsic_activated_abilities, granted_triggered_abilities, colors_paid, chosen_color, kicked,
    } = x;
    let has = |c: &CounterMap, d: &CounterMap| c.iter().all(|(k, n)| d.get(k).copied().unwrap_or(0) == *n);
    let sheet = |a: &Option<Characteristics>, b: &Option<Characteristics>| match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same_sheet(a, b),
        _ => false,
    };
    (owner, controller, base_controller, zone, card_id) == (&y.owner, &y.controller, &y.base_controller, &y.zone, &y.card_id)
        && (is_token, is_spell_copy, commodity, is_commander, visible_face)
            == (&y.is_token, &y.is_spell_copy, &y.commodity, &y.is_commander, &y.visible_face)
        && (damage_marked, has_deathtouch_damage, status, exerted_by, colors_paid, chosen_color, kicked)
            == (&y.damage_marked, &y.has_deathtouch_damage, &y.status, &y.exerted_by, &y.colors_paid, &y.chosen_color, &y.kicked)
        && (attachments, attached_to, linked_exile_source, exiled_with)
            == (&y.attachments, &y.attached_to, &y.linked_exile_source, &y.exiled_with)
        && (madness_pending, adventure_exile_pending, play_from_exile)
            == (&y.madness_pending, &y.adventure_exile_pending, &y.play_from_exile)
        && has(counters, &y.counters) && has(&y.counters, counters)
        && intrinsic_activated_abilities.len() == y.intrinsic_activated_abilities.len()
        && granted_triggered_abilities.is_empty() && y.granted_triggered_abilities.is_empty()
        && same_sheet(characteristics, &y.characteristics)
        && sheet(default_face_characteristics, &y.default_face_characteristics)
        && sheet(back_face_characteristics, &y.back_face_characteristics)
        && same_in_combat(state, a, b)
        // What effects make of them, or made of them as they left, and
        // whether a card is linked to one.
        && match (state.last_known_characteristics(a), state.last_known_characteristics(b)) {
            (Some(p), Some(q)) => same_sheet(p, q),
            (None, None) => match (state.characteristics_view(a), state.characteristics_view(b)) {
                (Some(p), Some(q)) => same_sheet(&p, &q),
                (p, q) => p.is_none() && q.is_none(),
            },
            _ => false,
        }
        && !state.objects.iter().any(|o| [o.linked_exile_source, o.exiled_with].iter().flatten().any(|s| *s == a || *s == b))
}

/// Is `o` a card in a hidden zone, or exiled face down, that `who` has not
/// seen there or since? An event names a card by the id it had before the
/// event moved it, so what became of it is followed.
fn unseen(state: &GameState, who: PlayerId, o: &GameObject) -> bool {
    let hidden = |id: ObjectId, zone: Zone| !state.player(who).known_cards.contains(&id) && match zone {
        Zone::Library(_) => true,
        Zone::Hand(p) => p != who,
        Zone::Exile => state.objects.get(id).is_some_and(|o| o.status.face_down),
        _ => false,
    };
    let (mut id, mut zone) = (o.id, o.zone);
    while hidden(id, zone) {
        let moved = state.event_log.iter().rev().find_map(|e| match e {
            GameEvent::ZoneChange { object_id, new_id, to, .. } if *object_id == id => Some((*new_id, *to)),
            _ => None,
        });
        match moved {
            Some((next, to)) if next != id => (id, zone) = (next, to),
            _ => return true,
        }
    }
    false
}

/// Neither is in combat, or both attack the same player or permanent and
/// neither is blocked.
fn same_in_combat(state: &GameState, a: ObjectId, b: ObjectId) -> bool {
    let Some(combat) = &state.combat else { return true };
    let blocks = |id| combat.blockers.iter().any(|x| x.object_id == id);
    if blocks(a) || blocks(b) { return false; }
    let attack = |id| combat.attackers.iter().find(|x| x.object_id == id);
    match (attack(a), attack(b)) {
        (None, None) => true,
        (Some(x), Some(y)) => (x.defending_player, x.defending_planeswalker) == (y.defending_player, y.defending_planeswalker)
            && !x.is_blocked && !y.is_blocked,
        _ => false,
    }
}

/// Do two sheets of characteristics say the same?
fn same_sheet(a: &Characteristics, b: &Characteristics) -> bool {
    let Characteristics {
        name, mana_cost, colors, types, subtypes, supertypes, power, toughness, loyalty, abilities_text: _, keywords,
        is_aura, is_fortification, is_class, saga_final_chapter, every_creature_type, lost_printed_abilities, cast_timing,
        cant_be_countered, static_abilities, enchant,
    } = a;
    (name, mana_cost, colors, types, subtypes, supertypes) == (&b.name, &b.mana_cost, &b.colors, &b.types, &b.subtypes, &b.supertypes)
        && (power, toughness, loyalty, keywords) == (&b.power, &b.toughness, &b.loyalty, &b.keywords)
        && (is_aura, is_fortification, is_class, saga_final_chapter, every_creature_type, lost_printed_abilities)
            == (&b.is_aura, &b.is_fortification, &b.is_class, &b.saga_final_chapter, &b.every_creature_type, &b.lost_printed_abilities)
        && (cast_timing, cant_be_countered) == (&b.cast_timing, &b.cant_be_countered)
        && match (static_abilities, &b.static_abilities) {
            (None, None) => true,
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b) || format!("{a:?}") == format!("{b:?}"),
            _ => false,
        }
        && match (enchant, &b.enchant) {
            (None, None) => true,
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b) || format!("{a:?}") == format!("{b:?}"),
            _ => false,
        }
}
