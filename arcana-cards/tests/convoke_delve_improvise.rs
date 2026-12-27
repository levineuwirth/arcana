// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ma: cards that print convoke, delve or improvise can be cast with
//! creatures, graveyard cards or artifacts instead of mana (CR 702.51,
//! 702.66, 702.126). The rules of the three are the engine's
//! (`arcana-core/tests/pay_with_cards.rs`); here each card is cast with them.
//!
//! Two cards that print one are not here, since the engine lacks something
//! they need: no mana may be spent on Hogaak, Arisen Necropolis, and the cost
//! of Merrow Skyswimmer has hybrid symbols, for which no creature is offered.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCostComponent as P;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, ManaColor};
use arcana_core::zones::Zone;

const CONVOKE: [&str; 36] = [
    "Ancient Imperiosaur", "Angel of Salvation", "Arboretum Elemental", "Astral Wingspan",
    "Autochthon Wurm", "Buxton, Decorated Host", "Conclave Equenaut", "Conclave Phalanx",
    "Disruptor of Currents", "Flight of Equenauts", "Guardian of Vitu-Ghazi", "Halo Hopper",
    "Interdisciplinary Mascot", "Kasla, the Broken Halo", "Kavu Primarch", "Knight-Errant of Eos",
    "Ledev Guardian", "Living Totem", "Lofty Dreams", "Loxodon Restorer", "Markov Baron",
    "Martyr's Soul", "Omni-Changeling", "Order of Sacred Dusk", "Referee Squad", "Root-Kin Ally",
    "Rosemane Centaur", "Seraph of the Masses", "Shivan Branch-Burner", "Siege Wurm",
    "Sun-Dappled Celebrant", "The Wandering Rescuer", "Wildfire Awakener", "Will-Forged Golem",
    "Worldsoul Colossus", "Zephyr Singer",
];

const DELVE: [&str; 7] = [
    "Gurmag Angler", "Hooting Mandrills", "Necropolis Fiend", "Shambling Attendants",
    "Sibsig Muckdraggers", "Sultai Scavenger", "Tombstalker",
];

const IMPROVISE: [&str; 12] = [
    "Barricade Breaker", "Bastion Inventor", "Enraged Giant", "Fen Hauler", "Foundry Assembler",
    "Freejam Regent", "Herald of Anguish", "Kappa Cannoneer", "Maverick Thopterist",
    "Sly Requisitioner", "Sweatworks Brawler", "Synth Infiltrator",
];

fn all() -> impl Iterator<Item = (&'static str, KeywordAbility)> {
    CONVOKE.into_iter().map(|n| (n, KeywordAbility::Convoke))
        .chain(DELVE.into_iter().map(|n| (n, KeywordAbility::Delve)))
        .chain(IMPROVISE.into_iter().map(|n| (n, KeywordAbility::Improvise)))
}

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn def(name: &str) -> &'static CardDefinition {
    let reg = catalog();
    reg.get(reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"))).unwrap()
}

fn put(s: &mut GameState, zone: Zone, name: &str) -> ObjectId {
    let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, 0, zone, card, def(name).base_characteristics.clone()));
    if zone == Zone::Battlefield { s.after_enter_battlefield(id); }
    id
}

fn mana_of(c: Color) -> ManaColor {
    match c {
        Color::White => ManaColor::White,
        Color::Blue => ManaColor::Blue,
        Color::Black => ManaColor::Black,
        Color::Red => ManaColor::Red,
        Color::Green => ManaColor::Green,
    }
}

/// A creature of that color with no abilities that bear on this.
fn creature_of(c: Color) -> &'static str {
    match c {
        Color::White => "Savannah Lions",
        Color::Blue => "Merfolk of the Pearl Trident",
        Color::Black => "Walking Corpse",
        Color::Red => "Hill Giant",
        Color::Green => "Grizzly Bears",
    }
}

/// The value of X where a cost has one.
const X: u32 = 2;

/// Player 0's first main phase with `name` in hand, and exactly what pays for
/// it: for convoke one creature for each symbol of the cost, new this turn,
/// and no mana; for the others one card for each generic mana, and mana for
/// the colored symbols. Two Grizzly Bears and an artifact of the opponent's
/// are out as well.
fn table(name: &str, by: &KeywordAbility) -> (GameState, ObjectId, Vec<ObjectId>) {
    table_without(name, by, |_| None)
}

/// The same, less the one of the cards that pay that `missing` picks from
/// their number.
fn table_without(
    name: &str, by: &KeywordAbility, missing: impl Fn(usize) -> Option<usize>,
) -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut s = GameState::new(2, 42);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..8 {
            let id = put(&mut s, Zone::Library(p), "Forest");
            s.objects.get_mut(id).unwrap().owner = p;
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    for theirs in ["Grizzly Bears", "Grizzly Bears", "Memnite"] {
        let id = put(&mut s, Zone::Battlefield, theirs);
        let o = s.objects.get_mut(id).unwrap();
        (o.owner, o.controller) = (1, 1);
    }
    let spell = put(&mut s, Zone::Hand(0), name);
    let (mut generic, mut colored) = (0, Vec::new());
    for &c in &def(name).base_characteristics.mana_cost.as_ref().expect("a cost").components {
        match c {
            P::Generic(n) => generic += n,
            P::X => generic += X,
            P::Colored(c) => colored.push(c),
            other => panic!("{name}: {other:?} in its cost"),
        }
    }
    let (zone, any) = match by {
        KeywordAbility::Delve => (Zone::Graveyard(0), "Forest"),
        _ => (Zone::Battlefield, "Memnite"),
    };
    let mut paying = vec![any; generic as usize];
    for c in colored {
        if *by == KeywordAbility::Convoke {
            paying.push(creature_of(c));
        } else {
            s.player_mut(0).mana_pool.add_mana(mana_of(c), 1, NULL_OBJECT_ID);
        }
    }
    if let Some(i) = missing(paying.len()) { paying.remove(i); }
    let helpers = paying.into_iter().map(|card| put(&mut s, zone, card)).collect();
    (s, spell, helpers)
}

/// The first cast of `spell` on offer, with X as large as it gets.
fn a_cast(s: &GameState, spell: ObjectId) -> Option<Action> {
    let x = |a: &Action| match a {
        Action::CastSpell { object_id, x_value, .. } if *object_id == spell => Some(x_value.unwrap_or(0)),
        _ => None,
    };
    let mut casts: Vec<Action> = legal_actions(s, catalog()).into_iter().filter(|a| x(a).is_some()).collect();
    casts.sort_by_key(|a| std::cmp::Reverse(x(a)));
    casts.into_iter().next()
}

/// Pass, and take the first answer to what is asked, until the stack is empty.
fn settle(mut s: GameState) -> GameState {
    for _ in 0..60 {
        if s.stack_size() == 0 && s.pending_choice.is_none() { return s; }
        let legal = legal_actions(&s, catalog());
        let a = legal.iter().find(|a| s.pending_choice.is_some() || matches!(a, Action::PassPriority)).expect("a move").clone();
        s = engine::step(s, a, catalog()).0;
    }
    panic!("the stack never emptied: {:?}", s.pending_choice);
}

/// The keyword is on the card once, and neither of the other two is.
#[test]
fn every_card_lists_the_keyword_it_prints() {
    let mut wrong = Vec::new();
    for (name, by) in all() {
        let got: Vec<_> = def(name).base_characteristics.keywords.iter()
            .filter(|k| matches!(k, KeywordAbility::Convoke | KeywordAbility::Delve | KeywordAbility::Improvise)).collect();
        if got != [&by] { wrong.push(format!("{name}: {got:?}, printed {by:?}")); }
    }
    assert!(wrong.is_empty(), "{} of {}: {wrong:#?}", wrong.len(), all().count());
}

/// Each card is cast with one creature, artifact or graveyard card for every
/// symbol it can pay for, resolves, and has tapped or exiled them all. With
/// one of them fewer it can't be cast.
#[test]
fn every_card_is_cast_with_what_its_keyword_lets_pay() {
    let mut wrong = Vec::new();
    for (name, by) in all() {
        let (s, spell, helpers) = table(name, &by);
        let Some(cast) = a_cast(&s, spell) else { wrong.push(format!("{name}: no cast is offered")); continue };
        if let Action::CastSpell { x_value: Some(x), .. } = cast {
            if x != X { wrong.push(format!("{name}: X is at most {x}, not {X}")); }
        }
        let s = engine::step(s, cast, catalog()).0;
        let used = |s: &GameState| helpers.iter().filter(|&&id| match by {
            KeywordAbility::Delve => s.objects.get(id).is_none_or(|o| o.zone != Zone::Graveyard(0)),
            _ => s.objects.get(id).is_some_and(|o| o.is_tapped()),
        }).count();
        if used(&s) != helpers.len() { wrong.push(format!("{name}: {} of {} helped", used(&s), helpers.len())); }
        if by == KeywordAbility::Delve {
            let exiled = s.objects.objects_in_zone(Zone::Exile).count();
            if exiled != helpers.len() { wrong.push(format!("{name}: {exiled} of {} exiled", helpers.len())); }
        }
        if s.player(0).mana_pool.total() != 0 { wrong.push(format!("{name}: mana is left")); }
        if s.stack_size() != 1 { wrong.push(format!("{name}: it is not on the stack")); }
        let card = catalog().card_id_by_name(name).unwrap();
        let s = settle(s);
        // These two print 0/0 and "enter as a copy", which they don't do yet.
        let dies = matches!(name, "Omni-Changeling" | "Synth Infiltrator");
        let zone = if dies { Zone::Graveyard(0) } else { Zone::Battlefield };
        if !s.objects.objects_in_zone(zone).any(|o| o.card_id == card) {
            wrong.push(format!("{name}: it did not resolve to {zone:?}"));
        }

        for (which, missing) in [("first", (|_| Some(0)) as fn(usize) -> Option<usize>), ("last", |n| Some(n - 1))] {
            let (s, spell, helpers) = table_without(name, &by, missing);
            let short = a_cast(&s, spell);
            let less = matches!(short, Some(Action::CastSpell { x_value: Some(x), .. }) if x < X);
            if short.is_some() && !less { wrong.push(format!("{name}: cast with {}, without the {which}", helpers.len())); }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// What a spell's helpers do is seen by the card that enters: Conclave
/// Phalanx counts the creatures tapped for it, and Martyr's Soul, which looks
/// for tapped lands, gets its counters when creatures paid.
#[test]
fn the_creatures_that_pay_stay_on_the_battlefield() {
    let by = KeywordAbility::Convoke;
    let (s, spell, helpers) = table("Conclave Phalanx", &by);
    let life = s.player(0).life;
    let s = engine::step(s.clone(), a_cast(&s, spell).expect("a cast"), catalog()).0;
    assert_eq!(settle(s).player(0).life - life, helpers.len() as i32 + 1, "each creature and the Phalanx");

    let (s, spell, _) = table("Martyr's Soul", &by);
    let s = settle(engine::step(s.clone(), a_cast(&s, spell).expect("a cast"), catalog()).0);
    let card = catalog().card_id_by_name("Martyr's Soul").unwrap();
    let soul = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == card).expect("it entered").id;
    assert_eq!(s.computed_power(soul), Some(5), "3/2 with two +1/+1 counters");
}
