// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nz: "gains your choice of first strike or lifelink until end of turn".
//! One keyword is chosen as the ability resolves (CR 608.2d), and no other is
//! gained. Every card that prints it is played up to the choice, and each
//! answer is taken.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceKind};
use arcana_core::effects::{KeywordAbility as K, ProtectionQuality};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::render::describe_action;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId, PtValue};
use arcana_core::zones::Zone;

/// How the choice is reached.
#[derive(Clone, Copy, Debug)]
enum By { Activating(usize), Casting, Attacking, Combat, AnotherEntering }
use By::*;

/// Who gains the keyword: the card itself, the first of the others, both, or
/// every creature its controller has.
#[derive(Clone, Copy, Debug)]
enum Who { Itself, Other, Both, Yours }
use Who::*;

const PROTECTION_FROM_RED: K = K::Protection(ProtectionQuality::Color(Color::Red));

type Row = (&'static str, By, Who, &'static [&'static str], i32, &'static [(&'static str, K)]);

/// The card, how, who, its other creatures, what it adds to power and
/// toughness, and the choices.
const CARDS: [Row; 17] = [
    ("Alchemist's Gift", Casting, Other, &["Grizzly Bears"], 1, &[("Deathtouch", K::Deathtouch), ("Lifelink", K::Lifelink)]),
    ("Angelic Skirmisher", Combat, Yours, &["Grizzly Bears"], 0,
        &[("First strike", K::FirstStrike), ("Vigilance", K::Vigilance), ("Lifelink", K::Lifelink)]),
    ("Argivian Avenger", Activating(0), Itself, &["Grizzly Bears"], -1,
        &[("Flying", K::Flying), ("Vigilance", K::Vigilance), ("Deathtouch", K::Deathtouch), ("Haste", K::Haste)]),
    ("Assassin Initiate", Activating(0), Itself, &["Grizzly Bears"], 0,
        &[("Flying", K::Flying), ("Deathtouch", K::Deathtouch), ("Lifelink", K::Lifelink)]),
    ("Ballroom Brawlers", Attacking, Both, &["Grizzly Bears", "Memnite"], 0,
        &[("First strike", K::FirstStrike), ("Lifelink", K::Lifelink)]),
    ("Butcher of the Horde", Activating(0), Itself, &["Grizzly Bears"], 0,
        &[("Vigilance", K::Vigilance), ("Lifelink", K::Lifelink), ("Haste", K::Haste)]),
    ("Golem Artisan", Activating(1), Other, &["Memnite", "Grizzly Bears"], 0,
        &[("Flying", K::Flying), ("Trample", K::Trample), ("Haste", K::Haste)]),
    ("Jodah's Avenger", Activating(0), Itself, &["Grizzly Bears"], -1,
        &[("Double strike", K::DoubleStrike), ("Protection from red", PROTECTION_FROM_RED), ("Vigilance", K::Vigilance), ("Shadow", K::Shadow)]),
    ("Linvala, Shield of Sea Gate", Activating(0), Yours, &["Grizzly Bears", "Memnite"], 0,
        &[("Hexproof", K::Hexproof), ("Indestructible", K::Indestructible)]),
    ("Manifold Mouse", Combat, Itself, &["Grizzly Bears"], 0, &[("Double strike", K::DoubleStrike), ("Trample", K::Trample)]),
    ("Sawtooth Avenger", Activating(0), Itself, &["Grizzly Bears"], 0,
        &[("Deathtouch", K::Deathtouch), ("Lifelink", K::Lifelink), ("Menace", K::Menace)]),
    ("Shifting Ceratops", Activating(0), Itself, &["Grizzly Bears"], 0,
        &[("Reach", K::Reach), ("Trample", K::Trample), ("Haste", K::Haste)]),
    ("Urza's Avenger", Activating(0), Itself, &["Grizzly Bears"], -1,
        &[("Banding", K::Banding), ("Flying", K::Flying), ("First strike", K::FirstStrike), ("Trample", K::Trample)]),
    ("Veteran Warleader", Activating(0), Itself, &["Hada Freeblade"], 0,
        &[("First strike", K::FirstStrike), ("Vigilance", K::Vigilance), ("Trample", K::Trample)]),
    ("Walking Sponge", Activating(0), Other, &["Akroma, Vision of Ixidor", "Grizzly Bears"], 0,
        &[("Flying", K::Flying), ("First strike", K::FirstStrike), ("Trample", K::Trample)]),
    ("Wingnut, Bat on the Belfry", AnotherEntering, Itself, &["Grizzly Bears"], 0,
        &[("Flying", K::Flying), ("Menace", K::Menace), ("Haste", K::Haste)]),
    ("Éowyn, Lady of Rohan", Combat, Other, &["Grizzly Bears"], 0, &[("First strike", K::FirstStrike), ("Vigilance", K::Vigilance)]),
];

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, registry().get(card).unwrap().initial_characteristics().clone()));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

/// My first main phase, with mana for anything and a library each.
fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    (s.turn.phase, s.turn.step) = (Phase::PreCombatMain, Step::Main);
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..8 {
            let id = add(&mut s, "Forest", Zone::Library(p), p);
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    for c in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green, ManaColor::Colorless] {
        s.player_mut(0).mana_pool.add_mana(c, 3, NULL_OBJECT_ID);
    }
    s
}

fn asked(s: &GameState) -> bool {
    s.pending_choice.as_ref().is_some_and(|c| matches!(c.kind, ChoiceKind::ChooseTriggerMode { .. }))
}

/// Pass, or answer with `aim` where it can be a target, until `until` holds.
fn go_on(mut s: GameState, aim: Option<ObjectId>, until: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..400 {
        if until(&s) { return s }
        let legal = legal_actions(&s, registry());
        let at_it = |a: &&Action| aim.is_some_and(|id| matches!(a, Action::SubmitResolutionChoice { response, .. }
            if format!("{response:?}").contains(&format!("Object({id})"))));
        let a = legal.iter().find(at_it).or(legal.iter().find(|a| a.is_pass())).unwrap_or(&legal[0]).clone();
        s = step(s, a, registry()).0;
    }
    panic!("it never came: {:?}", s.turn.step)
}

fn act(s: &GameState, what: &str, wanted: impl Fn(&Action) -> bool) -> GameState {
    let a = legal_actions(s, registry()).into_iter().find(|a| wanted(a)).unwrap_or_else(|| panic!("{what} is not offered"));
    step(s.clone(), a, registry()).0
}

fn attack(s: GameState, with: &[ObjectId]) -> GameState {
    let these = |a: &Action| matches!(a, Action::DeclareAttackers { attackers }
        if attackers.iter().map(|a| a.attacker).collect::<Vec<_>>() == with);
    let s = go_on(s, None, |s| legal_actions(s, registry()).iter().any(these));
    act(&s, "the attack", these)
}

/// The card and its others set up, and the state where its controller is
/// asked: the state, the card, and the others.
fn up_to_the_choice(row: &Row) -> (GameState, ObjectId, Vec<ObjectId>) {
    let (name, by, who, others, ..) = *row;
    let mut s = table();
    for theirs in ["Runeclaw Bear", "Memnite"] { add(&mut s, theirs, Zone::Battlefield, 1); }
    let me = add(&mut s, name, if matches!(by, Casting) { Zone::Hand(0) } else { Zone::Battlefield }, 0);
    let others: Vec<_> = others.iter().map(|n| add(&mut s, n, Zone::Battlefield, 0)).collect();
    if name == "Sawtooth Avenger" { s.objects.get_mut(me).unwrap().add_counters(CounterKind::PlusOnePlusOne, 5); }
    let aim = match who { Other | Both => Some(others[0]), _ if name == "Manifold Mouse" => Some(me), _ => None };
    let at = |targets: &[TargetChoice]| match targets {
        [] => aim.is_none(),
        [TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id))] => Some(*id) == aim,
        _ => false,
    };
    let s = match by {
        Activating(place) => act(&s, name, |a| matches!(a, Action::ActivateAbility { source, ability_index, targets, .. }
            if (*source, *ability_index) == (me, place) && at(&targets.targets))),
        Casting => act(&s, name, |a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == me && at(&targets.targets))),
        Attacking => attack(s, &[me]),
        Combat => s,
        AnotherEntering => {
            let next = add(&mut s, "Ornithopter", Zone::Hand(0), 0);
            act(&s, "Ornithopter", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == next))
        }
    };
    assert!(!asked(&s), "{name}: nothing is chosen yet");
    (go_on(s, aim, asked), me, others)
}

fn creatures(s: &GameState) -> Vec<ObjectId> {
    s.objects_in_zone(Zone::Battlefield).filter(|o| o.is_creature()).map(|o| o.id).collect()
}

fn which(s: &GameState, id: ObjectId, of: &[(&str, K)]) -> Vec<bool> { of.iter().map(|(_, k)| s.has_keyword(id, k)).collect() }

#[test]
fn one_keyword_is_chosen_and_only_that_one_changes() {
    let r = registry();
    for row in &CARDS {
        let (name, _, who, _, more, options) = *row;
        let loses = name == "Walking Sponge";
        let (s, me, others) = up_to_the_choice(row);
        assert_eq!(s.pending_choice.as_ref().unwrap().choosing_player, 0, "{name}");
        let answers: Vec<_> = legal_actions(&s, r).into_iter().filter(|a| matches!(a, Action::SubmitResolutionChoice { .. })).collect();
        assert_eq!(answers.iter().map(|a| describe_action(a, &s, r)).collect::<Vec<_>>(),
            options.iter().map(|(words, _)| words.to_string()).collect::<Vec<_>>(), "{name}");
        let gains = |id: ObjectId| match who {
            Itself => id == me,
            Other => id == others[0],
            Both => id == me || id == others[0],
            Yours => s.objects.get(id).unwrap().controller == 0,
        };
        assert!(creatures(&s).into_iter().any(gains), "{name}");
        for (i, a) in answers.into_iter().enumerate() {
            let after = step(s.clone(), a, r).0;
            assert!(after.pending_choice.is_none(), "{name}");
            let later = go_on(after.clone(), None, |s| s.turn.turn_number > after.turn.turn_number);
            for id in creatures(&s) {
                let (before, mut want) = (which(&s, id, options), which(&s, id, options));
                if gains(id) { want[i] = !loses; }
                assert_eq!(which(&after, id, options), want, "{name}: {} on {id}", options[i].0);
                assert_eq!(which(&later, id, options), before, "{name}: until end of turn");
                if !gains(id) || more == 0 { continue }
                let size = |s: &GameState| [s.computed_power(id), s.computed_toughness(id)].map(|n| PtValue::Fixed(n.unwrap()));
                let c = &s.objects.get(id).unwrap().characteristics;
                let printed = [c.power, c.toughness].map(Option::unwrap);
                assert_eq!(size(&later), printed, "{name}: until end of turn");
                assert_eq!(size(&after), printed.map(|n| PtValue::Fixed(n.resolve(None).unwrap() + more)), "{name}");
            }
        }
    }
}

/// Asked of its controller in each combat, the opponent's too. It doesn't
/// have vigilance itself.
#[test]
fn angelic_skirmisher_chooses_in_every_combat() {
    let row = CARDS.iter().find(|r| r.0 == "Angelic Skirmisher").unwrap();
    let (s, me, _) = up_to_the_choice(row);
    assert!(s.has_keyword(me, &K::Flying) && !s.has_keyword(me, &K::Vigilance));
    let turn = s.turn.turn_number;
    let s = act(&s, "vigilance", |a| describe_action(a, &s, registry()) == "Vigilance");
    let s = go_on(s, None, |s| s.turn.turn_number > turn && asked(s));
    assert_eq!((s.turn.turn_number, s.active_player(), s.pending_choice.as_ref().unwrap().choosing_player), (turn + 1, 1, 0));
}

/// "If that creature is equipped, it gains first strike and vigilance until
/// end of turn instead": nothing is asked.
#[test]
fn eowyn_gives_an_equipped_creature_both() {
    let mut s = table();
    add(&mut s, "Éowyn, Lady of Rohan", Zone::Battlefield, 0);
    let bear = add(&mut s, "Grizzly Bears", Zone::Battlefield, 0);
    let axe = add(&mut s, "Bonesplitter", Zone::Battlefield, 0);
    s.objects.get_mut(axe).unwrap().attached_to = Some(bear);
    let both = |s: &GameState| s.has_keyword(bear, &K::FirstStrike) && s.has_keyword(bear, &K::Vigilance);
    assert!(!both(&s));
    let s = go_on(s, Some(bear), |s| both(s) || asked(s));
    assert!(both(&s) && !asked(&s));
}

/// "Target Mouse you control".
#[test]
fn manifold_mouse_aims_at_a_mouse_of_yours() {
    let mut s = table();
    let mouse = add(&mut s, "Manifold Mouse", Zone::Battlefield, 0);
    let bear = add(&mut s, "Grizzly Bears", Zone::Battlefield, 0);
    let theirs = add(&mut s, "Manifold Mouse", Zone::Battlefield, 1);
    for (aim, at_it) in [(mouse, true), (bear, false), (theirs, false)] {
        let s = go_on(s.clone(), Some(aim), asked);
        let s = act(&s, "trample", |a| describe_action(a, &s, registry()) == "Trample");
        assert_eq!(s.has_keyword(aim, &K::Trample), at_it);
    }
}

/// "Each other attacking creature gets +1/+0 until end of turn."
#[test]
fn wingnut_helps_the_others_attack() {
    let mut s = table();
    let ids = ["Wingnut, Bat on the Belfry", "Grizzly Bears", "Memnite", "Runeclaw Bear"].map(|n| add(&mut s, n, Zone::Battlefield, 0));
    let power = |s: &GameState| ids.map(|id| s.computed_power(id).unwrap());
    let sizes = power(&s);
    assert_eq!(sizes, [1, 2, 1, 2]);
    let s = go_on(attack(s, &ids[..3]), None, |s| s.stack_is_empty());
    assert_eq!(power(&s), [1, 3, 2, 2]);
    let turn = s.turn.turn_number;
    let s = go_on(s, None, |s| s.turn.turn_number > turn);
    assert_eq!(power(&s), sizes);
}
