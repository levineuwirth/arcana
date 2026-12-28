// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "You may ... Do this only once each turn" (CR 603.2h, A1.5ko): the ability
//! triggers until its controller has done it that turn. Triggering uses
//! nothing up, and neither does saying no.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent, MoveCause};
use arcana_core::layers::Duration;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::triggers::{GrantedTrigger, TriggerFrequency, TriggeredAbilityDef, GRANTED_TRIGGER_ID_BASE};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

const ASK: [&str; 10] = [
    "Calix, Guided by Fate", "Deep Gnome Terramancer", "Donal, Herald of Wings", "Krile Baldesion",
    "Leonardo, the Balance", "Nykthos Paragon", "Ondu Spiritdancer", "Pantlaza, Sun-Favored",
    "Riveteers Ascendancy", "The Reaper, King No More",
];
/// What these offer is not written yet, so they never ask.
const SILENT: [&str; 3] = ["Earth Kingdom General", "G'raha Tia, Scion Reborn", "Rinoa, Angel Wing"];

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(instantiate_card_object(catalog(), id, p, zone, card));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase with `name` on the battlefield.
fn table(name: &str) -> (GameState, ObjectId) {
    let mut s = GameState::new(2, 603);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] { for _ in 0..8 { add(&mut s, p, "Plains", Zone::Library(p)); } }
    let id = add(&mut s, 0, name, Zone::Battlefield);
    (s, id)
}

fn enters(s: &mut GameState, p: PlayerId, name: &str) {
    let id = add(s, p, name, Zone::Hand(p));
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();
}

/// Opponent's creatures with a -1/-1 counter die, all at once.
fn shrunken_die(s: &mut GameState, count: usize) {
    let ids: Vec<_> = (0..count).map(|_| add(s, 1, "Grizzly Bears", Zone::Battlefield)).collect();
    for &id in &ids { s.objects.get_mut(id).unwrap().add_counters(CounterKind::MinusOneMinusOne, 1); }
    for id in ids { s.move_object_to_zone(id, Zone::Graveyard(1), MoveCause::StateBasedAction).unwrap(); }
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, catalog());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}, legal {legal:?}", s.pending_choice)).clone();
    step(s, action, catalog()).0
}

fn cast(mut s: GameState, name: &str) -> GameState {
    let id = add(&mut s, 0, name, Zone::Hand(0));
    act(s, name, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
}

/// What `name`, which is `id`, answers to happens once.
fn happen(mut s: GameState, name: &str, id: ObjectId) -> GameState {
    match name {
        "Calix, Guided by Fate" => {
            add(&mut s, 0, "Glorious Anthem", Zone::Battlefield);
            s.emit(GameEvent::DamageDealt { source: id, target: DamageTarget::Player(1), amount: 2, is_combat: true });
        }
        "Deep Gnome Terramancer" => enters(&mut s, 1, "Forest"),
        "Donal, Herald of Wings" => s = cast(s, "Ornithopter"),
        "Krile Baldesion" => {
            add(&mut s, 0, "Grizzly Bears", Zone::Graveyard(0));
            s = cast(s, "Zuran Orb");
        }
        "Leonardo, the Balance" => {
            let bear = add(&mut s, 0, "Grizzly Bears", Zone::Battlefield);
            Effect::CopyPermanentFor { target: bear, controller: 0 }.execute(&mut s);
        }
        "Nykthos Paragon" => s.gain_life(0, 1),
        "Ondu Spiritdancer" => enters(&mut s, 0, "Glorious Anthem"),
        "Pantlaza, Sun-Favored" => enters(&mut s, 0, "Grizzly Bears"),
        "Riveteers Ascendancy" => {
            add(&mut s, 0, "Ornithopter", Zone::Graveyard(0));
            let bear = add(&mut s, 0, "Grizzly Bears", Zone::Battlefield);
            Effect::SacrificePermanent { target: bear }.execute(&mut s);
        }
        "The Reaper, King No More" => shrunken_die(&mut s, 1),
        _ => unreachable!("{name}"),
    }
    s
}

/// Let everything resolve, answering each offer in turn from `say`. Who was
/// asked, in order.
fn resolve(mut s: GameState, say: &[bool]) -> (GameState, Vec<PlayerId>) {
    let mut asked = Vec::new();
    if s.pending_choice.is_none() { s = step(s, Action::PassPriority, catalog()).0; }
    for _ in 0..60 {
        let Some(choice) = s.pending_choice.clone() else {
            if s.stack.is_empty() {
                s.priority.give_to(0);
                return (s, asked);
            }
            s = step(s, Action::PassPriority, catalog()).0;
            continue;
        };
        if matches!(choice.kind, ChoiceKind::YesNo { .. } | ChoiceKind::OptionalCost { .. }) {
            let yes = *say.get(asked.len()).unwrap_or_else(|| panic!("asked once more: {choice:?}"));
            asked.push(choice.choosing_player);
            s = act(s, "answer", |a| matches!(a, Action::SubmitResolutionChoice { response:
                ChoiceResponse::YesNo { answer: b } | ChoiceResponse::OptionalCost { pay: b }, .. } if *b == yes));
        } else {
            // Anything else it needs: the first answer that takes something.
            let some = |a: &Action| match a {
                Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } => !selection.targets.is_empty(),
                Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. } => !picked.is_empty(),
                _ => true,
            };
            s = act(s, "choice", some);
        }
    }
    panic!("never settled");
}

fn counters(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().counters.get(&CounterKind::PlusOnePlusOne).copied().unwrap_or(0)
}

/// Each card that says so, and no other, has the count.
#[test]
fn the_cards_that_do_it_once_each_turn() {
    let reg = catalog();
    let mut have: Vec<_> = reg.iter()
        .filter(|(_, d)| d.triggered_abilities.iter().any(|a| a.frequency == TriggerFrequency::DoOncePerTurn))
        .map(|(_, d)| reg.interner().resolve(d.name).unwrap()).collect();
    have.sort_unstable();
    let mut want = [&ASK[..], &SILENT[..]].concat();
    want.sort_unstable();
    assert_eq!(have, want);
}

/// Decline, and the next event offers it again. Accept, and nothing more
/// comes that turn.
#[test]
fn declining_keeps_the_offer_and_accepting_ends_it() {
    for name in ASK {
        let (s, id) = table(name);
        let (s, asked) = resolve(happen(s, name, id), &[false]);
        assert_eq!(asked, [0], "{name}: the first event");
        let (s, asked) = resolve(happen(s, name, id), &[true]);
        assert_eq!(asked, [0], "{name}: after a no");
        let before = s.event_log.len();
        let (s, asked) = resolve(happen(s, name, id), &[]);
        assert!(asked.is_empty(), "{name}: after a yes");
        assert!(!s.event_log.iter().skip(before).any(|e| matches!(e, GameEvent::TriggerRemoved { .. })), "{name}");
    }
}

/// Two creatures die at once and The Reaper triggers for each. Once the first
/// is put onto the battlefield, the second ability does nothing.
#[test]
fn with_two_waiting_the_second_does_nothing_once_the_first_is_done() {
    let theirs = |s: &GameState| s.objects.objects_in_zone(Zone::Graveyard(1)).count();
    for (say, left) in [(&[true][..], 1), (&[false, true][..], 1), (&[false, false][..], 2)] {
        let (mut s, _) = table("The Reaper, King No More");
        shrunken_die(&mut s, 2);
        let on_stack = step(s.clone(), Action::PassPriority, catalog()).0;
        assert_eq!(on_stack.stack.len(), 2);
        let (s, asked) = resolve(s, say);
        assert_eq!((asked.len(), theirs(&s)), (say.len(), left), "{say:?}");
    }
}

/// "Its source's controller has not yet taken the indicated action": a new
/// controller hasn't, and the old one still has.
#[test]
fn a_new_controller_has_not_done_it() {
    let (mut s, paragon) = table("Nykthos Paragon");
    s.gain_life(0, 1);
    let (mut s, asked) = resolve(s, &[true]);
    assert_eq!((asked, counters(&s, paragon)), (vec![0], 1));
    Effect::ChangeControl { target: paragon, new_controller: 1 }.execute(&mut s);
    s.gain_life(1, 1);
    let (mut s, asked) = resolve(s, &[true]);
    assert_eq!((asked, counters(&s, paragon)), (vec![1], 2));
    s.gain_life(1, 1);
    let (mut s, asked) = resolve(s, &[]);
    assert!(asked.is_empty());
    Effect::ChangeControl { target: paragon, new_controller: 0 }.execute(&mut s);
    s.gain_life(0, 1);
    let (s, asked) = resolve(s, &[]);
    assert!(asked.is_empty());
    assert_eq!(counters(&s, paragon), 2);
}

/// A token has its abilities on itself and not in the catalog.
#[test]
fn a_tokens_own_ability_is_counted_too() {
    let (mut s, bear) = table("Grizzly Bears");
    let paragon = catalog().get(catalog().card_id_by_name("Nykthos Paragon").unwrap()).unwrap();
    let def = TriggeredAbilityDef { id: GRANTED_TRIGGER_ID_BASE + 1, ..paragon.triggered_abilities[0].clone() };
    s.objects.get_mut(bear).unwrap().granted_triggered_abilities
        .push(GrantedTrigger { def, duration: Duration::WhileSourceOnBattlefield, printed: true });
    for (say, now) in [(&[false][..], 0), (&[true][..], 1), (&[][..], 1)] {
        s.gain_life(0, 1);
        let asked;
        (s, asked) = resolve(s, say);
        assert_eq!((asked.len(), counters(&s, bear)), (say.len(), now));
    }
}

/// Donal, Herald of Wings copies the spell, whose copy becomes a token, and
/// only a nonlegendary creature spell with flying.
#[test]
fn donal_copies_the_creature_spell() {
    let here = |s: &GameState, name: &str| {
        let mut tokens: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| catalog().interner().resolve(o.characteristics.name) == Some(name))
            .map(|o| (o.controller, o.is_token)).collect();
        tokens.sort_unstable();
        tokens
    };
    for (say, want) in [(false, &[(0, false)][..]), (true, &[(0, false), (0, true)][..])] {
        let (s, _) = table("Donal, Herald of Wings");
        let (s, asked) = resolve(cast(s, "Ornithopter"), &[say]);
        assert_eq!((asked.len(), here(&s, "Ornithopter").as_slice()), (1, want));
    }
    for other in ["Memnite", "Linvala, Keeper of Silence"] {
        let (mut s, _) = table("Donal, Herald of Wings");
        for _ in 0..4 { s.player_mut(0).mana_pool.add(ManaUnit::plain(ManaColor::White, NULL_OBJECT_ID)); }
        let (s, asked) = resolve(cast(s, other), &[]);
        assert!(asked.is_empty(), "{other}");
        assert_eq!(here(&s, other), [(0, false)]);
    }
}

/// The next turn starts over.
#[test]
fn the_next_turn_offers_it_again() {
    let (mut s, paragon) = table("Nykthos Paragon");
    s.gain_life(0, 1);
    let (mut s, _) = resolve(s, &[true]);
    let turn = s.turn.turn_number;
    while s.turn.turn_number == turn || s.turn.step != Step::Main {
        s = act(s, "way on", |a| match a {
            Action::DeclareAttackers { attackers } => attackers.is_empty(),
            Action::DeclareBlockers { blockers } => blockers.is_empty(),
            a => matches!(a, Action::PassPriority),
        });
    }
    s.gain_life(0, 1);
    let (s, asked) = resolve(s, &[true]);
    assert_eq!((asked, counters(&s, paragon)), (vec![0], 2));
}
