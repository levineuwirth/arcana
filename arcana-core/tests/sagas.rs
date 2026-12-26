// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sagas (A1.5lf; CR 715, Comprehensive Rules of November 6, 2026).
//!
//! Chapter N triggers when lore counters are put on the Saga, it had fewer
//! than N and it has at least N (715.2b). The counter each turn is a
//! turn-based action as the precombat main phase begins (505.4, 715.3c). A
//! Saga with its final number of counters is sacrificed once no chapter
//! ability of its own that has triggered is still to leave the stack (715.4,
//! 704.5s).
//!
//! The Sagas here are made for the test: chapter N gains its controller
//! 10^(N-1) life, so the order of the `LifeGained` events is the story told.

use arcana_core::actions::Action;
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::record::Catchup;
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry, EntersWithSpec};
use arcana_core::replacement::CounterTarget;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerSelf, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

const LORE: CounterKind = CounterKind::Lore;

fn chapter_effect(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife { player: trig.controller, amount: 10u32.pow(trig.trigger_id - 1) }]
}

fn flip(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::Transform { target: trig.source }]
}

type EffectFn = fn(&GameState, &PendingTrigger, &CardRegistry) -> Vec<Effect>;

fn nth_counter(id: u32, kind: CounterKind, effect: EffectFn) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        id,
        trigger_condition: TriggerCondition::CounterAdded {
            on: TriggerSelf::Source, kind: Some(kind), chapter: Some(id),
        },
        intervening_if: None,
        effect,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    }
}

fn sheet(reg: &mut CardRegistry, name: &str, types: u16, subtype: &str) -> Characteristics {
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(reg.interner_mut().intern(subtype));
    let creature = types & TypeLine::CREATURE != 0;
    Characteristics {
        name: reg.interner_mut().intern(name),
        types: TypeLine(types),
        subtypes,
        power: creature.then_some(PtValue::Fixed(2)),
        toughness: creature.then_some(PtValue::Fixed(2)),
        ..Default::default()
    }
}

/// A Saga of `last` chapters that enters with a lore counter.
fn saga(reg: &mut CardRegistry, last: u32) -> CardId {
    let chars = sheet(reg, &format!("Saga of {last}"), TypeLine::ENCHANTMENT, "Saga");
    let mut def = CardDefinition::new(chars.name, chars)
        .with_enters_with(EntersWithSpec::Counters { kind: LORE, count: 1 });
    for n in 1..=last { def = def.with_triggered_ability(nth_counter(n, LORE, chapter_effect)); }
    reg.register(def)
}

/// Player `active`'s upkeep, twenty blank cards in each library.
fn upkeep(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 3);
    s.turn.turn_number = 3;
    s.turn.active_player = active;
    s.turn.phase = Phase::Beginning;
    s.turn.step = Step::Upkeep;
    s.priority.give_to(active);
    for p in [0u8, 1] {
        for _ in 0..20 {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(id, p, Zone::Library(p), 0, Characteristics {
                types: TypeLine::ENCHANTMENT.into(), ..Default::default()
            }));
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    s
}

/// `card` on player `owner`'s battlefield with `lore` counters already on it.
fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId, lore: u32) -> ObjectId {
    let id = s.allocate_object_id();
    let def = reg.get(card).unwrap();
    let mut obj = GameObject::new(id, owner, Zone::Battlefield, card, def.initial_characteristics().clone());
    if let Some(back) = def.alternate_face.as_ref().and_then(|a| a.as_transform()) {
        obj.back_face_characteristics = Some(back.characteristics.clone());
    }
    if lore > 0 { obj.add_counters(LORE, lore); }
    s.objects.insert(obj);
    id
}

/// One step of play: pass, or the first answer to a question.
fn act(s: GameState, reg: &CardRegistry) -> GameState {
    let actions = legal_actions(&s, reg);
    let a = actions.iter().find(|a| a.is_pass())
        .or_else(|| actions.iter().find(|a| !matches!(a, Action::Concede)))
        .expect("something to do").clone();
    step(s, a, reg).0
}

fn until(mut s: GameState, reg: &CardRegistry, what: &str, done: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..200 {
        if done(&s) { return s; }
        s = act(s, reg);
    }
    panic!("never reached: {what}");
}

/// Play on to `active`'s next precombat main phase, the moment they first
/// have priority in it.
fn next_main(s: GameState, reg: &CardRegistry, active: PlayerId) -> GameState {
    let from = s.turn.turn_number;
    let here = s.turn.phase == Phase::PreCombatMain;
    until(s, reg, "the precombat main phase", |s| s.turn.phase == Phase::PreCombatMain
        && s.turn.active_player == active && (!here || s.turn.turn_number != from))
}

fn resolved(s: GameState, reg: &CardRegistry) -> GameState {
    until(s, reg, "an empty stack", |s| s.stack_is_empty() && s.pending_choice.is_none())
}

fn lore(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).map_or(0, |o| o.count_counters(LORE))
}

fn here(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

/// The chapters that have resolved, in order.
fn told(s: &GameState) -> Vec<u32> {
    s.event_log.iter().filter_map(|e| match e {
        GameEvent::LifeGained { amount, .. } => Some(amount.ilog10() + 1),
        _ => None,
    }).collect()
}

fn sacrificed(s: &GameState, id: ObjectId) -> bool {
    s.event_log.iter().any(|e| matches!(e, GameEvent::Sacrifice { object_id, .. } if *object_id == id))
}

/// Put `n` lore counters on `id`, as an effect would. One player passes, so
/// that what triggered is on the stack when this returns.
fn add_lore(mut s: GameState, reg: &CardRegistry, id: ObjectId, n: u32) -> GameState {
    s.place_counters(CounterTarget::Object(id), LORE, n);
    act(s, reg)
}

// --- 505.4, 715.3c: the counter each turn -----------------------------------

#[test]
fn a_counter_each_turn_is_a_turn_based_action() {
    let mut reg = CardRegistry::new();
    let card = saga(&mut reg, 3);
    let mut s = upkeep(0);
    let mine = put(&mut s, &reg, 0, card, 1);
    let theirs = put(&mut s, &reg, 1, card, 1);
    let s = next_main(s, &reg, 0);
    assert_eq!((lore(&s, mine), lore(&s, theirs)), (2, 1), "only the active player's Saga");
    // Nobody can respond to the counter: what waits on the stack is chapter
    // II itself, the counter already there.
    assert_eq!(s.stack.len(), 1, "chapter II alone: {:?}", s.stack);
    assert_eq!(told(&s), Vec::<u32>::new());
    let s = resolved(s, &reg);
    assert_eq!(told(&s), [2]);
    let s = until(s, &reg, "the turn's end", |s| s.turn.phase == Phase::Ending);
    assert_eq!(lore(&s, mine), 2, "one counter a turn, none in the postcombat main phase");
}

#[test]
fn a_saga_is_told_from_start_to_finish() {
    for last in [1, 2, 3, 4, 6] {
        let mut reg = CardRegistry::new();
        let card = saga(&mut reg, last);
        let mut s = upkeep(0);
        let id = put(&mut s, &reg, 0, card, 0);
        s = add_lore(s, &reg, id, 1);
        s = resolved(s, &reg);
        assert_eq!(told(&s), [1], "{last}: chapter I as it enters");
        for n in 2..=last {
            assert!(here(&s, id), "{last}: still here before chapter {n}");
            s = next_main(s, &reg, 0);
            assert!(here(&s, id), "{last}: here while chapter {n} is on the stack");
            assert_eq!(lore(&s, id), n);
            s = resolved(s, &reg);
            assert_eq!(told(&s), (1..=n).collect::<Vec<_>>(), "{last}");
        }
        assert!(!here(&s, id) && sacrificed(&s, id), "{last}: sacrificed after its final chapter");
    }
}

// --- 715.2b: when a chapter triggers ----------------------------------------

#[test]
fn two_counters_at_once_trigger_two_chapters() {
    let mut reg = CardRegistry::new();
    let card = saga(&mut reg, 4);
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    let mut s = add_lore(s, &reg, id, 2);
    // Its controller says which goes on the stack first (CR 603.3b).
    let first = Catchup::new(false).missing(&s).expect("two chapters are two abilities");
    s = step(s, first, &reg).0;
    assert_eq!((lore(&s, id), s.stack.len()), (3, 2), "chapters II and III");
    let mut s = resolved(s, &reg);
    let mut t = told(&s);
    t.sort();
    assert_eq!(t, [2, 3]);
    // One counter below and one above the chapter: it is not crossed again.
    s = add_lore(s, &reg, id, 1);
    assert_eq!(told(&resolved(s, &reg)).last(), Some(&4));
}

#[test]
fn a_counter_put_back_triggers_its_chapter_again() {
    let mut reg = CardRegistry::new();
    let card = saga(&mut reg, 3);
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    s = resolved(add_lore(s, &reg, id, 1), &reg);
    Effect::RemoveCounters { target: id, kind: LORE, count: 1 }.execute(&mut s);
    s = resolved(add_lore(s, &reg, id, 1), &reg);
    assert_eq!(told(&s), [2, 2]);
    assert!(here(&s, id));
}

/// Both counters are put on before anything looks for triggers, and one is
/// gone by then: each event is read as it was when it happened.
#[test]
fn a_chapter_is_read_from_the_counters_there_were() {
    let mut reg = CardRegistry::new();
    let card = saga(&mut reg, 5);
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    s.place_counters(CounterTarget::Object(id), LORE, 1);
    s.place_counters(CounterTarget::Object(id), LORE, 1);
    Effect::RemoveCounters { target: id, kind: LORE, count: 2 }.execute(&mut s);
    let s = act(s, &reg);
    let mut t = told(&resolved(s, &reg));
    t.sort();
    assert_eq!(t, [2, 3]);
}

// --- 715.4, 704.5s: the sacrifice -------------------------------------------

#[test]
fn a_saga_stays_until_its_last_chapter_has_left_the_stack() {
    let mut reg = CardRegistry::new();
    let card = saga(&mut reg, 3);
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 2);
    let s = next_main(s, &reg, 0);
    assert!(here(&s, id), "three counters, chapter III on the stack");
    assert_eq!(s.stack.len(), 1);
    // Countered: it has left the stack, and has not resolved.
    let mut countered = s.clone();
    let entry = countered.stack.iter().next().unwrap().id;
    Effect::Counter { target: entry }.execute(&mut countered);
    let countered = act(countered, &reg);
    assert!(!here(&countered, id) && sacrificed(&countered, id), "sacrificed once it is countered");
    assert!(told(&countered).is_empty());
    let s = resolved(s, &reg);
    assert!(!here(&s, id) && sacrificed(&s, id), "sacrificed once it has resolved");
    assert_eq!(told(&s), [3]);
}

#[test]
fn a_last_chapter_with_no_target_does_not_hold_the_saga() {
    let mut reg = CardRegistry::new();
    let chars = sheet(&mut reg, "Saga of a target", TypeLine::ENCHANTMENT, "Saga");
    let mut last = nth_counter(2, LORE, chapter_effect);
    last.target_requirements = vec![TargetRequirement {
        filter: TargetFilter::Permanent(ObjectFilter::creature()),
        count: TargetCount::Exactly(1), controller: None,
    }];
    let card = reg.register(CardDefinition::new(chars.name, chars)
        .with_triggered_ability(nth_counter(1, LORE, chapter_effect))
        .with_triggered_ability(last));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    let s = next_main(s, &reg, 0);
    assert!(s.stack_is_empty() && !here(&s, id) && sacrificed(&s, id));
}

/// A last chapter that stops to ask a question is off the stack and has not
/// finished resolving. The Saga is still there for what it does next.
#[test]
fn a_last_chapter_that_asks_a_question_holds_the_saga() {
    fn ask_then_flip(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
        vec![Effect::Scry { player: trig.controller, count: 2 }, Effect::Transform { target: trig.source }]
    }
    let mut reg = CardRegistry::new();
    let front = sheet(&mut reg, "Saga that asks", TypeLine::ENCHANTMENT, "Saga");
    let back = sheet(&mut reg, "The answer", TypeLine::ENCHANTMENT | TypeLine::CREATURE, "Bear");
    let card = reg.register(CardDefinition::new(front.name, front)
        .with_transform_back(CardFace { name: back.name, characteristics: back, spell_ability: None })
        .with_triggered_ability(nth_counter(1, LORE, chapter_effect))
        .with_triggered_ability(nth_counter(2, LORE, ask_then_flip)));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    let s = until(next_main(s, &reg, 0), &reg, "the question", |s| s.pending_choice.is_some());
    assert!(s.stack_is_empty() && here(&s, id), "resolving, with the scry unanswered");
    let s = resolved(s, &reg);
    assert!(here(&s, id) && s.objects.get(id).unwrap().visible_face == 1, "it turned over");
}

/// The counter that reaches the last chapter holds the Saga only until it is
/// known what that counter triggered. Here it triggers nothing.
#[test]
fn a_last_chapter_that_does_not_trigger_does_not_hold_the_saga() {
    let mut reg = CardRegistry::new();
    let chars = sheet(&mut reg, "Saga untold", TypeLine::ENCHANTMENT, "Saga");
    let mut last = nth_counter(2, LORE, chapter_effect);
    last.intervening_if = Some(|_, _, _, _| false);
    let card = reg.register(CardDefinition::new(chars.name, chars)
        .with_triggered_ability(nth_counter(1, LORE, chapter_effect))
        .with_triggered_ability(last));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    let s = next_main(s, &reg, 0);
    assert!(s.stack_is_empty() && !here(&s, id), "gone before anyone has priority");
}

/// Only a chapter ability holds the sacrifice back, not everything the Saga
/// is the source of.
#[test]
fn another_ability_of_the_saga_does_not_hold_it() {
    let mut reg = CardRegistry::new();
    let chars = sheet(&mut reg, "Saga that listens", TypeLine::ENCHANTMENT, "Saga");
    let mut other = nth_counter(7, LORE, chapter_effect);
    other.trigger_condition = TriggerCondition::StepBegins {
        step: Step::Upkeep, whose: arcana_core::targets::ControllerConstraint::Any,
    };
    let card = reg.register(CardDefinition::new(chars.name, chars)
        .with_triggered_ability(nth_counter(1, LORE, chapter_effect))
        .with_triggered_ability(other));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 0);
    s.emit(GameEvent::StepBegins { step: Step::Upkeep });
    let mut s = act(s, &reg);
    assert_eq!(s.stack.len(), 1, "the upkeep ability");
    // A counter that no ability answers: the Saga has its final number.
    s.objects.get_mut(id).unwrap().add_counters(LORE, 1);
    s.priority.give_to(0);
    let s = act(s, &reg);
    assert!(!here(&s, id) && s.stack.len() == 1, "sacrificed under its other ability");
}

/// A last chapter that turns the Saga into something else leaves a permanent
/// with no chapter abilities, which nothing sacrifices.
#[test]
fn a_last_chapter_that_transforms_the_saga_keeps_it() {
    let mut reg = CardRegistry::new();
    let front = sheet(&mut reg, "Saga that turns", TypeLine::ENCHANTMENT, "Saga");
    let back = sheet(&mut reg, "What it became", TypeLine::ENCHANTMENT | TypeLine::CREATURE, "Bear");
    let card = reg.register(CardDefinition::new(front.name, front)
        .with_transform_back(CardFace { name: back.name, characteristics: back, spell_ability: None })
        .with_triggered_ability(nth_counter(1, LORE, chapter_effect))
        .with_triggered_ability(nth_counter(2, LORE, flip)));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    let s = resolved(next_main(s, &reg, 0), &reg);
    assert!(here(&s, id) && s.objects.get(id).unwrap().visible_face == 1);
    let at = lore(&s, id);
    let s = next_main(s, &reg, 0);
    assert!(here(&s, id), "still here a turn cycle later");
    assert_eq!(lore(&s, id), at, "and no lore counter is put on what is no Saga");
}

// --- What has chapter abilities ---------------------------------------------

/// The final chapter belongs to the face that is the Saga.
#[test]
fn a_saga_on_the_back_face_is_a_saga_only_there() {
    let mut reg = CardRegistry::new();
    let front = sheet(&mut reg, "Someone", TypeLine::CREATURE, "Human");
    let back = sheet(&mut reg, "Their story", TypeLine::ENCHANTMENT, "Saga");
    let card = reg.register(CardDefinition::new(front.name, front)
        .with_transform_back(CardFace { name: back.name, characteristics: back, spell_ability: None })
        .with_triggered_ability(nth_counter(1, LORE, chapter_effect))
        .with_triggered_ability(nth_counter(2, LORE, chapter_effect)));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 0);
    let mut s = next_main(s, &reg, 0);
    assert_eq!(lore(&s, id), 0, "the front is a creature");
    Effect::Transform { target: id }.execute(&mut s);
    let s = resolved(next_main(s, &reg, 0), &reg);
    assert_eq!((lore(&s, id), told(&s)), (1, vec![1]));
    let s = resolved(next_main(s, &reg, 0), &reg);
    assert_eq!(told(&s), [1, 2]);
    assert!(!here(&s, id) && sacrificed(&s, id));
}

/// "When this becomes level 2" is the same trigger on another counter
/// (122.7). It gives no permanent a chapter ability.
#[test]
fn the_nth_counter_of_another_kind_makes_no_saga() {
    let mut reg = CardRegistry::new();
    let chars = sheet(&mut reg, "A class", TypeLine::ENCHANTMENT, "Class");
    let card = reg.register(CardDefinition::new(chars.name, chars)
        .with_triggered_ability(nth_counter(2, CounterKind::Level, chapter_effect)));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 0);
    s.objects.get_mut(id).unwrap().add_counters(CounterKind::Level, 1);
    s.place_counters(CounterTarget::Object(id), CounterKind::Level, 1);
    let mut s = resolved(next_main(s, &reg, 0), &reg);
    assert_eq!((told(&s), lore(&s, id)), (vec![2], 0));
    s.place_counters(CounterTarget::Object(id), CounterKind::Level, 1);
    let mut s = resolved(next_main(s, &reg, 0), &reg);
    assert_eq!(told(&s), [2], "level 3 is not level 2 again");
    s.objects.get_mut(id).unwrap().add_counters(LORE, 5);
    let s = next_main(s, &reg, 0);
    assert!(here(&s, id), "lore counters on what is no Saga do nothing");
}

/// Nor is it a chapter on a Saga: the story is over after chapter II,
/// whatever the fifth charge counter would do (715.2d).
#[test]
fn the_nth_counter_of_another_kind_is_no_chapter() {
    let mut reg = CardRegistry::new();
    let chars = sheet(&mut reg, "Saga that charges", TypeLine::ENCHANTMENT, "Saga");
    let card = reg.register(CardDefinition::new(chars.name, chars)
        .with_triggered_ability(nth_counter(1, LORE, chapter_effect))
        .with_triggered_ability(nth_counter(2, LORE, chapter_effect))
        .with_triggered_ability(nth_counter(5, CounterKind::Charge, chapter_effect)));
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 1);
    let s = resolved(next_main(s, &reg, 0), &reg);
    assert_eq!(told(&s), [2]);
    assert!(!here(&s, id) && sacrificed(&s, id));
}

/// With its abilities gone a Saga has no chapter abilities: no counter goes
/// on it, and its final chapter number is 0 (715.2d, 715.3c, 715.4).
#[test]
fn a_saga_without_abilities_waits() {
    let mut reg = CardRegistry::new();
    let card = saga(&mut reg, 3);
    let mut s = upkeep(0);
    let id = put(&mut s, &reg, 0, card, 3);
    s.add_continuous_effect(ContinuousEffect::lose_all_abilities(id, id, Duration::Permanent));
    let s = next_main(s, &reg, 0);
    assert!(here(&s, id) && lore(&s, id) == 3 && s.stack_is_empty());
}
