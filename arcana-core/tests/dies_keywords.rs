// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jw and A1.5jc: persist, undying and afterlife look back at the
//! permanent as it last existed (CR 603.10a), and the player who
//! controlled it then controls the trigger (CR 603.3a).
//!
//! Before, the scan in `engine.rs` read the printed keywords of the object
//! that died and gave the trigger to its owner: a granted persist never
//! triggered, a lost one still did, and a stolen creature's afterlife
//! made tokens for the player it was stolen from. And +1/+1 and -1/-1
//! counters were removed in pairs before the creature died, where the two
//! state-based actions happen at once (CR 704.3), so the counters the
//! trigger looked back at were not the ones the creature died with.

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::layers::Duration;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::GameObject;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use arcana_core::{EngineYield, ObjectId};

struct Cards {
    reg: CardRegistry,
    bears: CardId,
    finks: CardId,
    wolf: CardId,
    ministrant: CardId,
    bolt: CardId,
    murder: CardId,
}

fn cards() -> Cards {
    let mut reg = CardRegistry::new();
    Cards {
        bears: arcana_cards::lea::grizzly_bears::register(&mut reg),
        finks: arcana_cards::uma::kitchen_finks::register(&mut reg),
        wolf: arcana_cards::inr::young_wolf::register(&mut reg),
        ministrant: arcana_cards::rvr::ministrant_of_obligation::register(&mut reg),
        bolt: arcana_cards::lea::lightning_bolt::register(&mut reg),
        murder: arcana_cards::isd::murder::register(&mut reg),
        reg,
    }
}

fn add(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

/// Player 0's main phase, with priority and mana for a Bolt and a Murder.
fn table() -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 3, 0);
    s
}

fn objects(sel: &TargetSelection) -> Vec<ObjectId> {
    sel.targets.iter().filter_map(|t| match t {
        TargetChoice::Object(o) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(o)) => Some(*o),
        _ => None,
    }).collect()
}

fn settle(mut s: GameState, mut y: EngineYield, reg: &CardRegistry) -> GameState {
    for _ in 0..100 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let EngineYield::PendingDecision { legal_actions, .. } = &y else { return s };
        let a = legal_actions.iter().find(|a| a.is_pass()).cloned()
            .or_else(|| legal_actions.iter().find(|a| !matches!(a, Action::Concede)).cloned())
            .expect("an action");
        (s, y) = step(s, a, reg);
    }
    panic!("the stack did not settle");
}

/// Cast `card` from player 0's hand at `target` and pass until the spell
/// has resolved; whatever triggered is then on the stack.
fn kill(mut s: GameState, c: &Cards, card: CardId, target: ObjectId) -> (GameState, EngineYield) {
    let spell = add(&mut s, &c.reg, 0, card, Zone::Hand(0));
    let cast = legal_actions(&s, &c.reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == spell && objects(targets) == vec![target]))
        .expect("the cast at that target is offered");
    let (mut s, mut y) = step(s, cast, &c.reg);
    // The spell is a new object on the stack (CR 400.7): follow the card.
    for _ in 0..10 {
        if !s.objects.objects_in_zone(Zone::Stack).any(|o| o.card_id == card) { return (s, y); }
        (s, y) = step(s, Action::PassPriority, &c.reg);
    }
    panic!("the spell did not resolve");
}

/// One pass of priority, so that state-based actions are performed and
/// what triggered is put on the stack.
fn look(s: GameState, c: &Cards) -> (GameState, EngineYield) {
    step(s, Action::PassPriority, &c.reg)
}

fn on_battlefield(s: &GameState, card: CardId) -> Vec<&GameObject> {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.card_id == card).collect()
}

fn in_graveyard(s: &GameState, card: CardId, owner: PlayerId) -> usize {
    s.objects.objects_in_zone(Zone::Graveyard(owner)).filter(|o| o.card_id == card).count()
}

/// The unchanged case: Kitchen Finks dies with no counter and returns
/// with a -1/-1 counter.
#[test]
fn printed_persist_returns_the_creature() {
    let c = cards();
    let mut s = table();
    let finks = add(&mut s, &c.reg, 0, c.finks, Zone::Battlefield);
    let (s, y) = kill(s, &c, c.bolt, finks);
    let s = settle(s, y, &c.reg);
    let back = on_battlefield(&s, c.finks);
    assert_eq!(back.len(), 1, "Kitchen Finks returned");
    assert_eq!(back[0].count_counters(CounterKind::MinusOneMinusOne), 1);
}

/// Persist that an effect gave the creature counts: it had the ability as
/// it left the battlefield (CR 603.10a).
#[test]
fn granted_persist_returns_the_creature() {
    let c = cards();
    let mut s = table();
    let bears = add(&mut s, &c.reg, 0, c.bears, Zone::Battlefield);
    Effect::GrantKeyword { target: bears, keyword: KeywordAbility::Persist, duration: Duration::EndOfTurn }
        .execute(&mut s);
    assert!(s.has_keyword(bears, &KeywordAbility::Persist));
    let (s, y) = kill(s, &c, c.bolt, bears);
    let s = settle(s, y, &c.reg);
    let back = on_battlefield(&s, c.bears);
    assert_eq!(back.len(), 1, "the bears returned");
    assert_eq!(back[0].count_counters(CounterKind::MinusOneMinusOne), 1);
    assert!(!s.has_keyword(back[0].id, &KeywordAbility::Persist),
        "the returned bears are a new object without the grant");
}

/// A creature that lost persist before it died does not return.
#[test]
fn a_creature_that_lost_persist_stays_dead() {
    let c = cards();
    let mut s = table();
    let finks = add(&mut s, &c.reg, 0, c.finks, Zone::Battlefield);
    Effect::LoseAllAbilities { target: finks, duration: Duration::EndOfTurn }.execute(&mut s);
    assert!(!s.has_keyword(finks, &KeywordAbility::Persist));
    let (s, y) = kill(s, &c, c.bolt, finks);
    assert!(s.stack_is_empty(), "nothing triggered");
    let s = settle(s, y, &c.reg);
    assert!(on_battlefield(&s, c.finks).is_empty());
    assert_eq!(in_graveyard(&s, c.finks, 0), 1);
}

/// Afterlife's trigger belongs to the player who controlled the creature
/// as it died, and that player makes the tokens (CR 603.3a, 702.135a).
#[test]
fn a_stolen_creatures_afterlife_makes_tokens_for_its_last_controller() {
    let c = cards();
    let mut s = table();
    let ministrant = add(&mut s, &c.reg, 0, c.ministrant, Zone::Battlefield);
    Effect::ChangeControl { target: ministrant, new_controller: 1 }.execute(&mut s);
    assert_eq!(s.objects.get(ministrant).unwrap().controller, 1);
    let (s, y) = kill(s, &c, c.murder, ministrant);
    assert_eq!(s.stack.last().map(|e| e.controller), Some(1),
        "the afterlife trigger is the last controller's");
    let s = settle(s, y, &c.reg);
    assert_eq!(in_graveyard(&s, c.ministrant, 0), 1, "the card is in its owner's graveyard");
    let tokens: Vec<PlayerId> = s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token).map(|o| o.controller).collect();
    assert_eq!(tokens, vec![1, 1], "two Spirit tokens, both the last controller's");
}

/// Persist's trigger belongs to the last controller too; the card comes
/// back under its owner's control (CR 702.79a).
#[test]
fn a_stolen_persist_creature_triggers_for_its_last_controller_and_returns_to_its_owner() {
    let c = cards();
    let mut s = table();
    let finks = add(&mut s, &c.reg, 0, c.finks, Zone::Battlefield);
    Effect::ChangeControl { target: finks, new_controller: 1 }.execute(&mut s);
    let (s, y) = kill(s, &c, c.bolt, finks);
    assert_eq!(s.stack.last().map(|e| e.controller), Some(1),
        "the persist trigger is the last controller's");
    let s = settle(s, y, &c.reg);
    let back = on_battlefield(&s, c.finks);
    assert_eq!(back.len(), 1);
    assert_eq!((back[0].owner, back[0].controller), (0, 0), "returned under its owner's control");
}

/// A1.5jc. Young Wolf (1/1, undying) with a +1/+1 counter is given two
/// -1/-1 counters. It dies as the counters would be removed in pairs, not
/// after: it had a +1/+1 counter on it, so undying does not trigger.
#[test]
fn undying_sees_the_plus_counter_the_creature_died_with() {
    let c = cards();
    let mut s = table();
    let wolf = add(&mut s, &c.reg, 0, c.wolf, Zone::Battlefield);
    Effect::AddCounters { target: wolf, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(&mut s);
    Effect::AddCounters { target: wolf, kind: CounterKind::MinusOneMinusOne, count: 2 }.execute(&mut s);
    let (s, y) = look(s, &c);
    assert!(s.stack_is_empty(), "undying did not trigger");
    let s = settle(s, y, &c.reg);
    assert!(on_battlefield(&s, c.wolf).is_empty(), "Young Wolf stayed dead");
    assert_eq!(in_graveyard(&s, c.wolf, 0), 1);
}

/// A1.5jc. Kitchen Finks (3/2, persist) with a +1/+1 counter and 2 damage
/// is given one -1/-1 counter: now 3/2 with 2 damage, it dies with the
/// -1/-1 counter on it, so persist does not trigger.
#[test]
fn persist_sees_the_minus_counter_the_creature_died_with() {
    let c = cards();
    let mut s = table();
    let finks = add(&mut s, &c.reg, 0, c.finks, Zone::Battlefield);
    Effect::AddCounters { target: finks, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(&mut s);
    s.objects.get_mut(finks).unwrap().damage_marked = 2;
    let (mut s, _) = look(s, &c);
    assert_eq!(on_battlefield(&s, c.finks).len(), 1, "4/3 with 2 damage lives");
    Effect::AddCounters { target: finks, kind: CounterKind::MinusOneMinusOne, count: 1 }.execute(&mut s);
    let (s, y) = look(s, &c);
    assert!(s.stack_is_empty(), "persist did not trigger");
    let s = settle(s, y, &c.reg);
    assert!(on_battlefield(&s, c.finks).is_empty(), "Kitchen Finks stayed dead");
    assert_eq!(in_graveyard(&s, c.finks, 0), 1);
}

/// On a creature that lives, the pairs are still removed (CR 704.5q).
#[test]
fn counters_on_a_survivor_are_still_removed_in_pairs() {
    let c = cards();
    let mut s = table();
    let finks = add(&mut s, &c.reg, 0, c.finks, Zone::Battlefield);
    Effect::AddCounters { target: finks, kind: CounterKind::PlusOnePlusOne, count: 2 }.execute(&mut s);
    Effect::AddCounters { target: finks, kind: CounterKind::MinusOneMinusOne, count: 1 }.execute(&mut s);
    let (s, _) = look(s, &c);
    let f = s.objects.get(finks).expect("Kitchen Finks lives");
    assert_eq!((f.count_counters(CounterKind::PlusOnePlusOne), f.count_counters(CounterKind::MinusOneMinusOne)), (1, 0));
}
