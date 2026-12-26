// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jm: "You control enchanted creature" is a static ability, applied in
//! layer 2 (CR 604.1, 613.1b). Control changes as the Aura becomes attached
//! and goes back as it leaves, with nothing on the stack; the newest effect
//! decides (CR 613.7), one that depends on another waits for it (CR 613.8),
//! and with none left the permanent goes back to the player under whose
//! control it entered (CR 110.2).

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::layers::{push_static_ability, ContinuousEffect, Duration, StaticAbilityDef};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::sba::apply_state_based_actions;
use arcana_core::state::GameState;
use arcana_core::turn::Step;
use arcana_core::types::{PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const WHILE: Duration = Duration::WhileSourceOnBattlefield;

/// Put a permanent onto the battlefield under `controller`, settled.
fn enter(s: &mut GameState, owner: PlayerId, controller: PlayerId, chars: Characteristics) -> ObjectId {
    let id = s.allocate_object_id();
    let mut o = GameObject::new(id, owner, Zone::Battlefield, 0, chars);
    o.controller = controller;
    s.objects.insert(o);
    s.after_enter_battlefield(id);
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn creature(s: &mut GameState, player: PlayerId) -> ObjectId {
    enter(s, player, player, body())
}

fn body() -> Characteristics {
    Characteristics {
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    }
}

fn control() -> ContinuousEffect { ContinuousEffect::attached_control(NULL_OBJECT_ID, WHILE) }
fn plus_two() -> ContinuousEffect { ContinuousEffect::attached_pt(NULL_OBJECT_ID, 2, 2, WHILE) }

/// An Aura with these printed static abilities, on nothing yet.
fn aura_with(s: &mut GameState, player: PlayerId, abilities: Vec<Vec<ContinuousEffect>>) -> ObjectId {
    let mut chars = Characteristics { types: TypeLine::ENCHANTMENT.into(), ..Default::default() };
    for parts in abilities {
        push_static_ability(&mut chars, StaticAbilityDef::new(parts));
    }
    enter(s, player, player, chars)
}

/// "You control enchanted permanent", under `player`, on `host`.
fn control_aura(s: &mut GameState, player: PlayerId, host: ObjectId) -> ObjectId {
    let aura = aura_with(s, player, vec![vec![control()]]);
    attach(s, aura, host);
    aura
}

fn attach(s: &mut GameState, aura: ObjectId, host: ObjectId) {
    Effect::Attach { equipment_or_aura: aura, target: host }.execute(s);
}

fn destroy(s: &mut GameState, id: ObjectId) {
    Effect::DestroyPermanent { target: id }.execute(s);
}

fn who(s: &GameState, id: ObjectId) -> PlayerId { s.objects.get(id).unwrap().controller }
fn sick(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).unwrap().status.summoning_sick }
fn settle(s: &mut GameState, id: ObjectId) { s.objects.get_mut(id).unwrap().status.summoning_sick = false; }

/// Every change of control so far: what, from whom, to whom.
fn changes(s: &GameState) -> Vec<(ObjectId, PlayerId, PlayerId)> {
    s.event_log.iter().filter_map(|e| match e {
        GameEvent::ControlChanged { object_id, old, new_ctrl } => Some((*object_id, *old, *new_ctrl)),
        _ => None,
    }).collect()
}

/// The spell or ability `by` takes control of `target` until end of turn.
fn threaten(s: &mut GameState, by: ObjectId, target: ObjectId, player: PlayerId) {
    s.currently_resolving = Some(by);
    Effect::ChangeControlEot { target, new_controller: player }.execute(s);
    s.currently_resolving = None;
}

/// The next end step begins, and what triggers then resolves in order.
fn end_step(s: &mut GameState) {
    let reg = CardRegistry::new();
    for t in s.take_matching_delayed_triggers(&GameEvent::StepBegins { step: Step::End }, &reg) {
        for e in (t.effect_override.expect("a delayed trigger carries its effect"))(s, &t, &reg) {
            e.execute(s);
        }
    }
}

#[test]
fn control_comes_and_goes_with_the_aura() {
    let mut s = GameState::new(2, 0);
    let c = creature(&mut s, 1);
    let aura = control_aura(&mut s, 0, c);
    assert_eq!(who(&s, c), 0);
    assert!(sick(&s, c), "newly controlled (CR 302.6)");
    settle(&mut s, c);
    destroy(&mut s, aura);
    assert_eq!(who(&s, c), 1);
    assert!(sick(&s, c), "newly controlled when it goes back, too");
    assert_eq!(changes(&s), [(c, 1, 0), (c, 0, 1)], "once each way");
    assert!(s.stack_is_empty() && s.delayed_triggers.is_empty());
}

/// Working control out again changes nothing where the answer is the same.
#[test]
fn control_that_comes_out_the_same_is_left_alone() {
    let mut s = GameState::new(2, 0);
    let own = creature(&mut s, 0);
    let aura = control_aura(&mut s, 0, own);
    let second = control_aura(&mut s, 0, own);
    destroy(&mut s, aura);
    destroy(&mut s, second);
    assert_eq!((who(&s, own), sick(&s, own)), (0, false));
    assert!(changes(&s).is_empty());

    // Taken once, then every effect on it but one comes and goes.
    let theirs = creature(&mut s, 1);
    let first = control_aura(&mut s, 0, theirs);
    settle(&mut s, theirs);
    let again = control_aura(&mut s, 0, theirs);
    let elsewhere = control_aura(&mut s, 0, own);
    destroy(&mut s, first);
    destroy(&mut s, elsewhere);
    Effect::ChangeControl { target: theirs, new_controller: 0 }.execute(&mut s);
    destroy(&mut s, again);
    assert_eq!((who(&s, theirs), sick(&s, theirs)), (0, false));
    assert_eq!(changes(&s), [(theirs, 1, 0)]);
}

#[test]
fn the_newest_control_effect_decides() {
    let mut s = GameState::new(4, 0);
    let c = creature(&mut s, 3);
    let [a, b, d] = [0, 1, 2].map(|p| control_aura(&mut s, p, c));
    assert_eq!(who(&s, c), 2);
    destroy(&mut s, d);
    assert_eq!(who(&s, c), 1);
    destroy(&mut s, a);
    assert_eq!(who(&s, c), 1, "an older effect ending changes nothing");
    destroy(&mut s, b);
    assert_eq!(who(&s, c), 3);
    assert_eq!(changes(&s), [(c, 3, 0), (c, 0, 1), (c, 1, 2), (c, 2, 1), (c, 1, 3)]);
}

/// It goes back to whoever it was put onto the battlefield under, not to its
/// owner (CR 110.2, 110.2a).
#[test]
fn control_goes_back_to_the_player_it_entered_under() {
    let mut s = GameState::new(3, 0);
    let reanimated = enter(&mut s, 0, 1, body());
    let aura = control_aura(&mut s, 2, reanimated);
    assert_eq!(who(&s, reanimated), 2);
    destroy(&mut s, aura);
    assert_eq!(who(&s, reanimated), 1);
}

#[test]
fn whoever_takes_the_aura_takes_the_creature() {
    let mut s = GameState::new(3, 0);
    let c = creature(&mut s, 1);
    let aura = control_aura(&mut s, 0, c);
    let thief = control_aura(&mut s, 2, aura);
    assert_eq!((who(&s, aura), who(&s, c)), (2, 2));
    destroy(&mut s, thief);
    assert_eq!((who(&s, aura), who(&s, c)), (0, 0));
    Effect::ChangeControl { target: aura, new_controller: 1 }.execute(&mut s);
    assert_eq!((who(&s, aura), who(&s, c)), (1, 1), "a one-shot effect on the Aura counts too");
}

/// "You" in the older Aura is settled only once the effect on that Aura has
/// applied, so the older Aura applies after it, and after the newer Aura on
/// the creature (CR 613.8b).
#[test]
fn an_effect_waits_for_the_one_it_depends_on() {
    let mut s = GameState::new(4, 0);
    let c = creature(&mut s, 3);
    let older = control_aura(&mut s, 0, c);
    let _newer = control_aura(&mut s, 1, c);
    assert_eq!(who(&s, c), 1);
    // Taking it for the player who has it changes nothing, so nothing waits.
    let same = control_aura(&mut s, 0, older);
    assert_eq!(who(&s, c), 1);
    destroy(&mut s, same);
    control_aura(&mut s, 2, older);
    assert_eq!((who(&s, older), who(&s, c)), (2, 2));
}

/// Two Auras on each other depend on each other, so they go by timestamp
/// (CR 613.8b), and the answer is found.
#[test]
fn auras_that_control_each_other_settle() {
    let mut s = GameState::new(2, 0);
    let a = aura_with(&mut s, 0, vec![vec![control()]]);
    let b = aura_with(&mut s, 1, vec![vec![control()]]);
    attach(&mut s, a, b);
    assert_eq!((who(&s, a), who(&s, b)), (0, 0));
    attach(&mut s, b, a);
    assert_eq!((who(&s, a), who(&s, b)), (0, 0));
    destroy(&mut s, a);
    assert_eq!(who(&s, b), 1);
}

/// Only the loop itself is taken in timestamp order. Both Auras still wait
/// for the newest effect, which is not part of it.
#[test]
fn auras_that_control_each_other_wait_for_a_third_effect() {
    let mut s = GameState::new(2, 0);
    let a = aura_with(&mut s, 0, vec![vec![control()]]);
    let b = aura_with(&mut s, 1, vec![vec![control()]]);
    attach(&mut s, a, b);
    attach(&mut s, b, a);
    Effect::ChangeControl { target: a, new_controller: 1 }.execute(&mut s);
    assert_eq!((who(&s, a), who(&s, b)), (1, 1));
}

#[test]
fn an_aura_that_moves_gives_one_back_and_takes_the_other() {
    let mut s = GameState::new(3, 0);
    let [first, second] = [1, 1].map(|p| creature(&mut s, p));
    let moved = control_aura(&mut s, 0, first);
    let newer = control_aura(&mut s, 2, second);
    attach(&mut s, moved, second);
    assert_eq!(who(&s, first), 1);
    assert_eq!(who(&s, second), 0, "a new timestamp as it is attached (CR 613.7e)");
    destroy(&mut s, moved);
    assert_eq!(who(&s, second), 2);
    destroy(&mut s, newer);
    assert_eq!(who(&s, second), 1);
}

/// An Equipment that comes off stays on the battlefield (CR 704.5n), and what
/// it was on goes back all the same.
#[test]
fn control_ends_as_an_equipment_comes_off() {
    let mut s = GameState::new(2, 0);
    let host = creature(&mut s, 1);
    let mut chars = Characteristics { types: TypeLine::ARTIFACT.into(), ..Default::default() };
    push_static_ability(&mut chars, StaticAbilityDef::new(vec![control()]));
    let equipment = enter(&mut s, 0, 0, chars);
    attach(&mut s, equipment, host);
    assert_eq!(who(&s, host), 0);
    s.objects.get_mut(host).unwrap().characteristics.types = TypeLine::ARTIFACT.into();
    apply_state_based_actions(&mut s);
    assert_eq!(s.objects.get(equipment).unwrap().attached_to, None);
    assert_eq!(who(&s, host), 1);
}

/// Control until end of turn, over and under an Aura's, ends by itself and
/// leaves whatever else applies in charge.
#[test]
fn control_for_a_turn_ends_alone() {
    // Over an Aura that is still there.
    let mut s = GameState::new(2, 0);
    let c = creature(&mut s, 1);
    let aura = control_aura(&mut s, 0, c);
    threaten(&mut s, 900, c, 1);
    assert_eq!(who(&s, c), 1);
    end_step(&mut s);
    assert_eq!(who(&s, c), 0, "back to the Aura's controller");
    destroy(&mut s, aura);
    assert_eq!(who(&s, c), 1);

    // Over an Aura that changes hands, or leaves, before the end.
    for leaves in [false, true] {
        let mut s = GameState::new(4, 0);
        let c = creature(&mut s, 3);
        let aura = control_aura(&mut s, 0, c);
        threaten(&mut s, 900, c, 1);
        if leaves { destroy(&mut s, aura) }
        else { Effect::ChangeControl { target: aura, new_controller: 2 }.execute(&mut s) }
        // The older Aura waits for the effect that changes its "you", so it
        // now applies after the Threaten (CR 613.8b).
        assert_eq!(who(&s, c), if leaves { 1 } else { 2 });
        end_step(&mut s);
        assert_eq!(who(&s, c), if leaves { 3 } else { 2 });
    }

    // Under an Aura that came later: the end changes nothing.
    let mut s = GameState::new(3, 0);
    let c = creature(&mut s, 2);
    threaten(&mut s, 900, c, 1);
    control_aura(&mut s, 0, c);
    settle(&mut s, c);
    let before = changes(&s);
    end_step(&mut s);
    assert_eq!((who(&s, c), sick(&s, c)), (0, false));
    assert_eq!(changes(&s), before);
}

/// Two spells take it for the turn; each trigger ends its own spell's effect,
/// in whichever order they resolve.
#[test]
fn each_control_for_a_turn_ends_its_own() {
    for (first, between) in [(900, 1), (901, 0)] {
        let mut s = GameState::new(3, 0);
        let c = creature(&mut s, 2);
        threaten(&mut s, 900, c, 0);
        threaten(&mut s, 901, c, 1);
        assert_eq!(who(&s, c), 1);
        Effect::EndControl { target: c, given_by: first }.execute(&mut s);
        assert_eq!(who(&s, c), between);
        end_step(&mut s);
        assert_eq!(who(&s, c), 2);
    }
}

/// A player who takes control for the turn of what their Aura gave them keeps
/// it if the Aura leaves, and loses it when any control for the turn ends: as
/// the end step begins, until A1.5jn moves them all to cleanup (CR 514.2).
#[test]
fn control_for_a_turn_of_what_you_control_outlasts_the_aura() {
    let mut s = GameState::new(2, 0);
    let c = creature(&mut s, 1);
    let aura = control_aura(&mut s, 0, c);
    threaten(&mut s, 900, c, 0);
    assert_eq!(changes(&s), [(c, 1, 0)]);
    destroy(&mut s, aura);
    assert_eq!(who(&s, c), 0);
    end_step(&mut s);
    assert_eq!(who(&s, c), 1);
}

/// Control applies in layer 2 and abilities are lost in layer 6, so an Aura
/// without abilities still gives control (CR 613.6). A separate +2/+2 line
/// is gone; one that belongs to the same ability goes on.
#[test]
fn an_aura_that_loses_its_abilities_still_gives_control() {
    for (abilities, power) in [
        (vec![vec![control()], vec![plus_two()]], 2),
        (vec![vec![control(), plus_two()]], 4),
    ] {
        for lost_first in [false, true] {
            let mut s = GameState::new(2, 0);
            let c = creature(&mut s, 1);
            let aura = aura_with(&mut s, 0, abilities.clone());
            let lose = |s: &mut GameState| s.add_continuous_effect(
                ContinuousEffect::lose_all_abilities(900, aura, Duration::Permanent));
            if lost_first { lose(&mut s); }
            attach(&mut s, aura, c);
            if !lost_first {
                assert_eq!((who(&s, c), s.computed_power(c)), (0, Some(4)));
                lose(&mut s);
            }
            assert_eq!(who(&s, c), 0, "lost before it was attached: {lost_first}");
            assert_eq!(s.computed_power(c), Some(power), "lost before it was attached: {lost_first}");
            assert_eq!(changes(&s).len(), 1);
            // Working it out again still finds the Aura.
            let other = control_aura(&mut s, 1, c);
            destroy(&mut s, other);
            assert_eq!(who(&s, c), 0);
        }
    }
}

/// Control is tied to the static abilities a permanent has: take them away
/// or give it others and control follows at once.
#[test]
fn control_follows_the_static_abilities_a_permanent_has() {
    let mut s = GameState::new(2, 0);
    let c = creature(&mut s, 1);
    let plain = aura_with(&mut s, 0, vec![vec![plus_two()]]);
    attach(&mut s, plain, c);
    assert_eq!(who(&s, c), 1);
    let gives_control = Some(vec![StaticAbilityDef::new(vec![control()])].into());
    for (abilities, controller) in [(gives_control, 0), (None, 1)] {
        s.remove_continuous_effects(|e| e.source == plain && e.printed.is_some());
        s.objects.get_mut(plain).unwrap().characteristics.static_abilities = abilities;
        s.install_printed_statics(plain);
        assert_eq!(who(&s, c), controller);
    }
    assert_eq!(changes(&s), [(c, 1, 0), (c, 0, 1)]);
}

/// The Aura and the creature leave together, so the creature leaves under the
/// Aura's control whichever moves first (CR 603.10a). One that stays goes back
/// once they have all left.
#[test]
fn what_leaves_with_the_aura_leaves_under_its_control() {
    for aura_first in [true, false] {
        let mut s = GameState::new(2, 0);
        let [c, stays] = [1, 1].map(|p| creature(&mut s, p));
        let aura = control_aura(&mut s, 0, c);
        let other = control_aura(&mut s, 0, stays);
        let targets = if aura_first { vec![aura, other, c] } else { vec![c, aura, other] };
        Effect::ForEach { targets, effect: Box::new(Effect::DestroyPermanent { target: NULL_OBJECT_ID }) }
            .execute(&mut s);
        assert!(!s.objects.contains(c) && !s.objects.contains(aura) && !s.objects.contains(other));
        assert_eq!(s.lki(c).unwrap().controller, 0, "Aura first: {aura_first}");
        assert_eq!(who(&s, stays), 1);
        assert_eq!(changes(&s), [(c, 1, 0), (stays, 1, 0), (stays, 0, 1)]);
    }
}

/// A permanent that leaves takes what was said about its control with it.
#[test]
fn a_permanent_that_leaves_is_forgotten() {
    let mut s = GameState::new(2, 0);
    let c = creature(&mut s, 1);
    Effect::ChangeControl { target: c, new_controller: 0 }.execute(&mut s);
    threaten(&mut s, 900, c, 1);
    destroy(&mut s, c);
    assert!(s.continuous_effects.is_empty());
    end_step(&mut s);
    assert_eq!(changes(&s).len(), 2);
}
