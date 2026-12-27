// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5mw: an Aura stays only on what its enchant ability allows (CR 303.4c,
//! 704.5m). Before, the ability was asked as the Aura was cast and never
//! again, so Pacifism stayed on a land that had stopped being a creature.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{AlternateFace, CardDefinition, CardRegistry};
use arcana_core::sba::apply_state_based_actions;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetFilter};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, ManaColor, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

/// Test Auras that do nothing, one for each kind of enchant ability.
const GROUNDED: &str = "Enchant creature without flying";
const FLIER: &str = "Enchant creature with flying";
const NONBLACK: &str = "Enchant nonblack creature";
const SMALL: &str = "Enchant creature with power 3 or less";
const TAPPED: &str = "Enchant tapped creature";
const YOURS: &str = "Enchant creature you control";
const THEIRS: &str = "Enchant creature an opponent controls";
const LAND: &str = "Enchant land";
const PLAYER: &str = "Enchant player";

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut reg = arcana_cards::build_catalog();
        let creature = ObjectFilter::creature;
        for (name, filter) in [
            (GROUNDED, creature().without_keyword(KeywordAbility::Flying)),
            (FLIER, creature().with_keyword(KeywordAbility::Flying)),
            (NONBLACK, creature().without_colors(ColorSet::black())),
            (SMALL, creature().with_max_power(3)),
            (TAPPED, creature().tapped_only()),
            (YOURS, creature().controlled_by(ControllerConstraint::You)),
            (THEIRS, creature().controlled_by(ControllerConstraint::Opponent)),
            (LAND, ObjectFilter { types: Some(TypeLine::LAND.into()), ..ObjectFilter::default() }),
        ] {
            aura(&mut reg, name, TargetFilter::Permanent(filter));
        }
        aura(&mut reg, PLAYER, TargetFilter::Player);
        reg
    })
}

fn aura(reg: &mut CardRegistry, name: &str, enchant: TargetFilter) {
    let name = reg.interner_mut().intern(name);
    let subtypes = SubtypeSet::from_names(reg.interner_mut(), ["Aura"]);
    reg.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    }).with_enchant(enchant));
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(instantiate_card_object(catalog(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase, with cards to draw.
fn table() -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..8 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    s
}

/// `name`, on the battlefield under `player` and attached to `host` by an
/// effect.
fn attached(s: &mut GameState, player: PlayerId, name: &str, host: ObjectId) -> ObjectId {
    let id = put(s, player, Zone::Battlefield, name);
    attach(s, id, host);
    id
}

fn attach(s: &mut GameState, equipment_or_aura: ObjectId, target: ObjectId) {
    Effect::Attach { equipment_or_aura, target }.execute(s);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Now { On, Unattached, Graveyard }

fn now(s: &GameState, attachment: ObjectId, host: ObjectId) -> Now {
    match s.objects.get(attachment).filter(|o| o.zone.is_battlefield()) {
        None => Now::Graveyard,
        Some(o) if o.attached_to == Some(host) => Now::On,
        Some(o) => {
            assert_eq!(o.attached_to, None, "attached to something else");
            Now::Unattached
        }
    }
}

fn animate(s: &mut GameState, target: ObjectId) {
    let duration = Duration::EndOfTurn;
    Effect::AddType { target, types: TypeLine::CREATURE.into(), duration }.execute(s);
    Effect::SetBasePT { target, power: 2, toughness: 2, duration }.execute(s);
}

fn gain(s: &mut GameState, id: ObjectId, keyword: KeywordAbility) {
    s.add_continuous_effect(ContinuousEffect::grant_keyword(NULL_OBJECT_ID, id, keyword, Duration::EndOfTurn));
}

fn take(s: &mut GameState, target: ObjectId, new_controller: PlayerId) {
    Effect::ChangeControl { target, new_controller }.execute(s);
}

/// Pass until the next turn begins.
fn next_turn(mut s: GameState) -> GameState {
    let turn = s.turn.turn_number;
    for _ in 0..80 {
        if s.turn.turn_number != turn { return s; }
        let legal = legal_actions(&s, catalog());
        let action = legal.iter().find(|a| a.is_pass()).or(legal.first()).expect("an action").clone();
        s = step(s, action, catalog()).0;
    }
    panic!("the turn did not end");
}

/// An Aura of `player`'s on `host`, which player 0 controls. `change` gets
/// the Aura and the host; what becomes of the Aura is `after`.
struct Case {
    what: &'static str,
    aura: &'static str,
    player: PlayerId,
    host: &'static str,
    change: fn(&mut GameState, ObjectId, ObjectId),
    after: Now,
}

#[test]
fn an_aura_stays_only_on_what_it_can_enchant() {
    use Now::*;
    let cases = [
        Case { what: "gains flying", aura: GROUNDED, player: 1, host: "Grizzly Bears", after: Graveyard,
            change: |s, _, host| gain(s, host, KeywordAbility::Flying) },
        Case { what: "loses flying", aura: FLIER, player: 1, host: "Storm Crow", after: Graveyard,
            change: |s, _, host| { s.add_continuous_effect(ContinuousEffect::remove_keyword(
                NULL_OBJECT_ID, host, KeywordAbility::Flying, Duration::EndOfTurn)); } },
        Case { what: "gains something else", aura: FLIER, player: 1, host: "Storm Crow", after: On,
            change: |s, _, host| gain(s, host, KeywordAbility::Trample) },
        Case { what: "becomes black", aura: NONBLACK, player: 1, host: "Grizzly Bears", after: Graveyard,
            change: |s, _, host| { s.add_continuous_effect(ContinuousEffect::set_color(
                NULL_OBJECT_ID, host, ColorSet::black(), Duration::EndOfTurn)); } },
        Case { what: "grows to 4 power", aura: SMALL, player: 1, host: "Grizzly Bears", after: Graveyard,
            change: |s, _, target| Effect::AddCounters { target, kind: CounterKind::PlusOnePlusOne, count: 2 }.execute(s) },
        Case { what: "grows to 3 power", aura: SMALL, player: 1, host: "Grizzly Bears", after: On,
            change: |s, _, target| Effect::AddCounters { target, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(s) },
        // "You" is the controller of the Aura, not of the creature.
        Case { what: "the creature is taken", aura: YOURS, player: 0, host: "Grizzly Bears", after: Graveyard,
            change: |s, _, host| take(s, host, 1) },
        Case { what: "the Aura is taken", aura: YOURS, player: 0, host: "Grizzly Bears", after: Graveyard,
            change: |s, aura, _| take(s, aura, 1) },
        Case { what: "both are taken", aura: YOURS, player: 0, host: "Grizzly Bears", after: On,
            change: |s, aura, host| { take(s, aura, 1); take(s, host, 1); } },
        Case { what: "the Aura's controller takes the creature", aura: THEIRS, player: 1, host: "Grizzly Bears", after: Graveyard,
            change: |s, _, host| take(s, host, 1) },
        Case { what: "anyone's creature is taken", aura: "Pacifism", player: 0, host: "Grizzly Bears", after: On,
            change: |s, _, host| take(s, host, 1) },
        // An Aura targets only as it is cast.
        Case { what: "gains hexproof and shroud", aura: "Pacifism", player: 1, host: "Grizzly Bears", after: On,
            change: |s, _, host| { gain(s, host, KeywordAbility::Hexproof); gain(s, host, KeywordAbility::Shroud); } },
    ];
    let mut wrong = Vec::new();
    for case in cases {
        let mut s = table();
        let host = put(&mut s, 0, Zone::Battlefield, case.host);
        let aura = attached(&mut s, case.player, case.aura, host);
        apply_state_based_actions(&mut s);
        assert_eq!(now(&s, aura, host), On, "{}, {}: at first", case.aura, case.what);
        (case.change)(&mut s, aura, host);
        apply_state_based_actions(&mut s);
        if now(&s, aura, host) != case.after { wrong.push(format!("{}, {}: {:?}", case.aura, case.what, now(&s, aura, host))); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn an_aura_falls_off_a_creature_that_untaps() {
    let mut s = table();
    let host = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    s.objects.get_mut(host).unwrap().tap();
    let aura = attached(&mut s, 1, TAPPED, host);
    apply_state_based_actions(&mut s);
    assert_eq!(now(&s, aura, host), Now::On);
    Effect::Untap { target: host }.execute(&mut s);
    apply_state_based_actions(&mut s);
    assert_eq!(now(&s, aura, host), Now::Graveyard);
}

/// Mutavault is a creature until end of turn, and a land all along.
#[test]
fn an_animated_land_loses_the_auras_that_enchant_a_creature() {
    for (name, after) in [("Pacifism", Now::Graveyard), (LAND, Now::On)] {
        let mut s = table();
        let host = put(&mut s, 0, Zone::Battlefield, "Mutavault");
        animate(&mut s, host);
        let aura = attached(&mut s, 1, name, host);
        apply_state_based_actions(&mut s);
        assert_eq!(now(&s, aura, host), Now::On, "{name}, animated");
        let s = next_turn(s);
        assert_eq!(now(&s, aura, host), after, "{name}, the turn after");
    }
}

/// All the actions of a check happen at once (CR 704.3), so what counts is
/// the creature as the check begins. A Giant with lethal damage gives its
/// controller's creatures flying: the Aura that can't enchant a flier goes in
/// the same check as the Giant, though the Bears don't fly after it.
#[test]
fn an_aura_is_judged_as_the_check_begins() {
    let mut s = table();
    let host = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let aura = attached(&mut s, 1, GROUNDED, host);
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    s.add_continuous_effect(ContinuousEffect::filtered_keyword(
        giant, ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        KeywordAbility::Flying, Duration::WhileSourceOnBattlefield));
    s.objects.get_mut(giant).unwrap().damage_marked = 3;
    assert!(s.has_keyword(host, &KeywordAbility::Flying));
    apply_state_based_actions(&mut s);
    assert!(!s.has_keyword(host, &KeywordAbility::Flying), "the Giant is dead");
    assert_eq!(now(&s, aura, host), Now::Graveyard);
}

/// A token that is a copy of an Aura has its enchant ability too.
#[test]
fn a_copy_of_an_aura_enchants_the_same() {
    let mut s = table();
    let host = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let aura = attached(&mut s, 0, YOURS, host);
    Effect::CopyPermanent { target: aura }.execute(&mut s);
    let copy = s.objects.iter().find(|o| o.is_token).expect("the token").id;
    attach(&mut s, copy, host);
    apply_state_based_actions(&mut s);
    assert_eq!(now(&s, copy, host), Now::On);
    take(&mut s, host, 1);
    apply_state_based_actions(&mut s);
    assert_eq!(now(&s, copy, host), Now::Graveyard);
}

/// CR 701.3b: an effect that would attach an Aura to what it can't enchant
/// leaves it where it is. One that enchants a player goes on no permanent
/// (CR 702.5d).
#[test]
fn an_aura_does_not_move_onto_what_it_cannot_enchant() {
    let mut s = table();
    let mine = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let also_mine = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let theirs = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let aura = attached(&mut s, 0, YOURS, mine);
    attach(&mut s, aura, theirs);
    assert_eq!(now(&s, aura, mine), Now::On, "it didn't move");
    assert!(s.objects.get(theirs).unwrap().attachments.is_empty());
    attach(&mut s, aura, also_mine);
    assert_eq!(now(&s, aura, also_mine), Now::On, "it moved");

    for name in [LAND, PLAYER] {
        let loose = attached(&mut s, 0, name, mine);
        assert_eq!(now(&s, loose, mine), Now::Unattached, "{name}");
        apply_state_based_actions(&mut s);
        assert_eq!(now(&s, loose, mine), Now::Graveyard, "{name}");
    }
}

/// The same for an Equipment and what is no creature.
#[test]
fn an_equipment_does_not_move_onto_what_is_no_creature() {
    let mut s = table();
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let vault = put(&mut s, 0, Zone::Battlefield, "Mutavault");
    let loose = attached(&mut s, 0, "Bonesplitter", vault);
    assert_eq!(now(&s, loose, vault), Now::Unattached);
    let equipment = attached(&mut s, 0, "Bonesplitter", bears);
    attach(&mut s, equipment, vault);
    apply_state_based_actions(&mut s);
    assert_eq!(now(&s, equipment, bears), Now::On, "it didn't move");
    animate(&mut s, vault);
    attach(&mut s, equipment, vault);
    assert_eq!(now(&s, equipment, vault), Now::On, "it moved onto the animated land");
}

/// "Enchant creature or Vehicle": cast on a Vehicle that nobody has crewed,
/// the Aura is there a turn later. A creature may be chosen as well, and an
/// artifact that is neither may not.
#[test]
fn an_aura_for_a_creature_or_vehicle_stays_on_an_uncrewed_vehicle() {
    for name in ["Aether Meltdown", "Mists of Littjara", "Silken Strength"] {
        let mut s = table();
        let copter = put(&mut s, 0, Zone::Battlefield, "Smuggler's Copter");
        let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
        put(&mut s, 0, Zone::Battlefield, "Sol Ring");
        let card = put(&mut s, 0, Zone::Hand(0), name);
        for color in [ManaColor::Blue, ManaColor::Green] {
            for _ in 0..2 { s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
        }
        let on = |id| move |a: &Action| match a {
            Action::CastSpell { object_id, targets, .. } => *object_id == card
                && targets.targets[..] == [TargetChoice::Object(id)],
            _ => false,
        };
        let casts: Vec<Action> = legal_actions(&s, catalog()).into_iter()
            .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card)).collect();
        assert!(casts.iter().any(on(bears)), "{name} on a creature");
        assert!(casts.iter().all(|a| on(bears)(a) || on(copter)(a)), "{name} on nothing else: {casts:?}");
        let cast = casts.into_iter().find(on(copter)).unwrap_or_else(|| panic!("{name} on a Vehicle"));
        s = step(s, cast, catalog()).0;
        while !s.stack.is_empty() || s.pending_choice.is_some() {
            let legal = legal_actions(&s, catalog());
            let action = legal.iter().find(|a| a.is_pass()).or(legal.first()).expect("an action").clone();
            s = step(s, action, catalog()).0;
        }
        let aura = s.objects.iter()
            .find(|o| o.zone.is_battlefield() && Some(o.card_id) == catalog().card_id_by_name(name))
            .unwrap_or_else(|| panic!("{name} resolved")).id;
        let mut s = s;
        animate(&mut s, copter);
        let s = next_turn(s);
        assert!(!s.is_creature_now(copter));
        assert_eq!(now(&s, aura, copter), Now::On, "{name}");
    }
}

/// Every registered face that is an Aura carries its enchant ability on its
/// sheet, which is where the check reads it, except these back faces: their
/// files give none, and they may stay on any permanent (A1.5mz). Take a name
/// out when its file says what it enchants.
#[test]
fn every_aura_carries_its_enchant_ability() {
    const WITHOUT: [&str; 22] = [
        "A-Brinebound Gift", "A-Catlike Curiosity", "A-Dorothea's Retribution", "A-Gutter Shortcut",
        "A-Lanterns' Lift", "A-Spectral Binding", "Ancestor's Embrace", "Brinebound Gift",
        "Catlike Curiosity", "Clever Distraction", "Dorothea's Retribution", "Drogskol Armaments",
        "Ghastly Haunting", "Ghastly Mimicry", "Gutter Shortcut", "Infectious Curse",
        "Katilda's Rising Dawn", "Lanterns' Lift", "Sinner's Judgment", "Spectral Binding",
        "Strangling Grasp", "Twinblade Invocation",
    ];
    let reg = arcana_cards::build_catalog();
    let (mut with, mut without) = (0, Vec::new());
    for (_, card) in reg.iter() {
        let other = match &card.alternate_face {
            Some(AlternateFace::Adventure(f) | AlternateFace::Mdfc(f) | AlternateFace::Split(f) | AlternateFace::Transform(f)) => Some(&f.characteristics),
            None => None,
        };
        for sheet in std::iter::once(&card.base_characteristics).chain(other).filter(|c| c.is_aura) {
            if sheet.enchant.is_some() { with += 1; } else { without.push(reg.interner().resolve(sheet.name).unwrap()); }
        }
    }
    without.sort_unstable();
    assert_eq!(without, WITHOUT);
    assert!(with >= 870, "{with} Auras with an enchant ability");
}
