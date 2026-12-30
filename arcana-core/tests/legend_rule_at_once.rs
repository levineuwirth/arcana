// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! CR 704.3: all the state-based actions of one check happen at once, and
//! what the legend rule buries (CR 704.5j) goes with the rest.
//!
//! Before, creatures with no toughness were buried first and the legend
//! rule asked its question after them, so its loser left on its own, and
//! what had triggered went on the stack before the check was over.
use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::engine::step;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, PlayerId};
use arcana_core::zones::Zone;

const NORN: &str = "Elesh Norn, Grand Cenobite";
const HOUND: &str = "Isamaru, Hound of Konda";
const HUNTER: &str = "High-Society Hunter";
const ELEMENTAL: &str = "Fire Elemental";
const VISIONARY: &str = "Elvish Visionary";

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

/// Player 0's first main phase, with ten Mountains in each library.
fn table(r: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 20261230);
    s.turn.active_player = 0;
    s.turn.turn_number = 2;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..10 {
            let id = add(&mut s, r, p, "Mountain", Zone::Library(p));
            s.player_mut(p).library_top_to_bottom.insert(0, id);
        }
    }
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap();
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    id
}

fn enter(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = add(s, r, p, name, Zone::Hand(p));
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("entered")
}

fn act(s: GameState, r: &CardRegistry, pick: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, r);
    let chosen = legal.iter().find(|a| pick(a)).unwrap_or_else(|| panic!("no such action: {legal:?}")).clone();
    step(s, chosen, r).0
}

/// What the legend rule is asking about.
fn asked(s: &GameState) -> Vec<ObjectId> {
    match s.pending_choice.as_ref().map(|c| &c.kind) {
        Some(ChoiceKind::PickCards { candidates, .. }) => candidates.clone(),
        other => panic!("the legend rule asks; pending {other:?}"),
    }
}

fn keep(s: GameState, r: &CardRegistry, id: ObjectId) -> GameState {
    act(s, r, |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::PickCards { picked }, .. } if *picked == [id]))
}

fn stays(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) }

/// The Oracle's scenario. Two Elesh Norns leave the Hunter and the
/// Elemental no toughness; the Norn not kept dies with them, so the Hunter
/// sees two other creatures die.
#[test]
fn the_loser_dies_with_the_creatures_that_have_no_toughness() {
    let r = registry();
    let mut s = table(&r);
    let norns = [0, 1].map(|_| enter(&mut s, &r, 0, NORN));
    let hunter = enter(&mut s, &r, 1, HUNTER);
    let elemental = enter(&mut s, &r, 1, ELEMENTAL);
    let s = act(s, &r, Action::is_pass);
    assert_eq!(asked(&s), norns);
    assert!(stays(&s, hunter) && stays(&s, elemental), "nothing has happened while the question is open");
    let s = keep(s, &r, norns[1]);
    assert!(stays(&s, norns[1]));
    for gone in [norns[0], hunter, elemental] { assert!(!stays(&s, gone)); }
    assert_eq!(s.stack.len() + s.pending_trigger_queue.len(), 2, "one for the Elemental, one for the Norn");
}

/// Two names, two questions, one check: the first loser's bonus is still
/// there as the second leaves.
#[test]
fn both_questions_are_answered_before_either_loser_leaves() {
    let r = registry();
    let mut s = table(&r);
    let norns = [0, 1].map(|_| enter(&mut s, &r, 0, NORN));
    let hounds = [0, 1].map(|_| enter(&mut s, &r, 0, HOUND));
    let mut s = act(s, &r, Action::is_pass);
    let mut left = vec![norns, hounds];
    while let Some(i) = left.iter().position(|pair| s.pending_choice.is_some() && asked(&s) == *pair) {
        assert!(norns.iter().chain(&hounds).all(|&id| stays(&s, id)), "both questions come first");
        let pair = left.remove(i);
        s = keep(s, &r, pair[0]);
    }
    assert!(left.is_empty(), "each pair is asked about");
    assert!(stays(&s, norns[0]) && stays(&s, hounds[0]));
    assert!(!stays(&s, norns[1]) && !stays(&s, hounds[1]));
    assert_eq!(script::last_known_power(&s, hounds[1]), Some(6), "2, and 2 from each Norn");
}

/// The loser leaves with the counters it has, not after they cancel (CR
/// 704.5q is of the same check).
#[test]
fn the_loser_leaves_with_both_kinds_of_counter() {
    let r = registry();
    let mut s = table(&r);
    let hounds = [0, 1].map(|_| enter(&mut s, &r, 0, HOUND));
    for id in hounds {
        let o = s.objects.get_mut(id).unwrap();
        o.add_counters(CounterKind::PlusOnePlusOne, 1);
        o.add_counters(CounterKind::MinusOneMinusOne, 1);
    }
    let s = keep(act(s, &r, Action::is_pass), &r, hounds[0]);
    assert_eq!(s.objects.get(hounds[0]).unwrap().count_counters(CounterKind::PlusOnePlusOne), 0);
    let left_with = |id| s.event_log.iter().any(|e|
        matches!(e, GameEvent::CounterRemoved { object_id, .. } if *object_id == id));
    assert!(left_with(hounds[0]), "the kept one's counters cancel");
    assert!(!left_with(hounds[1]), "the other's never do");
}

/// CR 603.3: what has triggered goes on the stack once the check is over,
/// not while its question is open.
#[test]
fn nothing_goes_on_the_stack_while_the_question_is_open() {
    let r = registry();
    let mut s = table(&r);
    let hounds = [0, 1].map(|_| enter(&mut s, &r, 0, HOUND));
    enter(&mut s, &r, 0, VISIONARY);
    let s = act(s, &r, Action::is_pass);
    asked(&s);
    assert!(s.stack_is_empty() && s.pending_trigger_queue.is_empty());
    let s = keep(s, &r, hounds[0]);
    assert_eq!(s.stack.len(), 1, "the Visionary's draw");
}
