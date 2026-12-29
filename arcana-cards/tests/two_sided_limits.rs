// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5op: a filter with a least and a greatest mana value or power keeps
//! both: "mana value 2 or 3", "1/1". The later bound used to replace the
//! earlier one. Desynchronization, whose filter leaves out all that is
//! historic, is here too.

use std::sync::OnceLock;

use arcana_core::actions::{Action, AdditionalCostPayment};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

/// Artifacts of mana value 0 to 6.
const ARTIFACTS: [&str; 7] = ["Ornithopter", "Bonesplitter", "Mind Stone", "Worn Powerstone", "Hedron Archive", "Gilded Lotus", "Wurmcoil Engine"];
/// Creatures of 0/1, 1/1 and 2/1, each of mana value 1.
const SMALL: [&str; 3] = ["Birds of Paradise", "Llanowar Elves", "Elite Vanguard"];

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, registry().get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    if zone.is_battlefield() {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

type Cards = Vec<(&'static str, ObjectId)>;

/// Player 0's main phase, with mana for anything, and these cards in `zone`.
fn table(names: &[&'static str], zone: Zone) -> (GameState, Cards) {
    let mut s = GameState::new(2, 7);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    // `offered` knows an object by its number, so no other number may be one.
    for _ in 0..1000 { s.allocate_object_id(); }
    let cards = names.iter().map(|&name| (name, put(&mut s, name, zone, 0))).collect();
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 8, NULL_OBJECT_ID);
    }
    (s, cards)
}

/// Which of these cards the actions now offered name.
fn offered(s: &GameState, cards: &Cards, of: impl Fn(&Action) -> bool) -> Vec<&'static str> {
    let about: Vec<String> = legal_actions(s, registry()).iter().filter(|a| of(a)).map(|a| format!("{a:?}")).collect();
    cards.iter().filter(|(_, id)| about.iter().any(|a| {
        a.split(|c: char| !c.is_ascii_digit()).any(|n| n == id.to_string())
    })).map(|&(name, _)| name).collect()
}

fn activates(id: ObjectId, n: usize) -> impl Fn(&Action) -> bool {
    move |a| matches!(a, Action::ActivateAbility { source, ability_index, .. } if *source == id && *ability_index == n)
}

/// Pass until a question is asked or nothing is left on the stack.
fn passed(mut s: GameState) -> GameState {
    while s.pending_choice.is_none() && !s.stack_is_empty() { s = step(s, Action::PassPriority, registry()).0; }
    s
}

/// Take the first such action, and pass.
fn act(s: GameState, what: &str, of: impl Fn(&Action) -> bool) -> GameState {
    let action = legal_actions(&s, registry()).into_iter().find(of).unwrap_or_else(|| panic!("{what} is offered"));
    passed(step(s, action, registry()).0)
}

fn cast(mut s: GameState, name: &str) -> GameState {
    let id = put(&mut s, name, Zone::Hand(0), 0);
    act(s, name, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
}

fn size(s: &GameState, cards: &Cards) -> Vec<(i32, i32)> {
    cards.iter().map(|c| (script::power_of(s, c.1), script::toughness_of(s, c.1))).collect()
}

/// "An artifact card with mana value 4 or 5", as it enters.
#[test]
fn a_search_keeps_to_both_bounds() {
    for (creature, library, finds) in [
        ("Trophy Mage", &ARTIFACTS[..], vec!["Worn Powerstone"]),
        ("Tribute Mage", &ARTIFACTS[..], vec!["Mind Stone"]),
        ("Transit Mage", &ARTIFACTS[..], vec!["Hedron Archive", "Gilded Lotus"]),
        ("Micromancer", &["Lightning Bolt", "Counterspell", "Divination"][..], vec!["Lightning Bolt"]),
        // The top three cards of the library.
        ("The Fifteenth Doctor", &ARTIFACTS[1..4], vec!["Mind Stone", "Worn Powerstone"]),
    ] {
        let (s, cards) = table(library, Zone::Library(0));
        let s = cast(s, creature);
        assert!(s.pending_choice.is_some(), "{creature} asks what to take");
        assert_eq!(offered(&s, &cards, |_| true), finds, "{creature}");
    }
}

/// "Target Equipment you control with mana value 2 or 3".
#[test]
fn frodo_takes_equipment_of_mana_value_two_or_three() {
    let equipment = ["Bonesplitter", "Vulshok Morningstar", "Loxodon Warhammer"];
    let (s, cards) = table(&equipment, Zone::Battlefield);
    let s = cast(s, "Frodo, Determined Hero");
    assert_eq!(offered(&s, &cards, |_| true), equipment[1..]);
}

/// "A creature card with mana value X".
#[test]
fn metathran_aerostat_puts_down_exactly_x() {
    let (mut s, cards) = table(&["Llanowar Elves", "Grizzly Bears", "Centaur Courser"], Zone::Hand(0));
    let aerostat = put(&mut s, "Metathran Aerostat", Zone::Battlefield, 0);
    let s = act(s, "X = 2", |a| activates(aerostat, 0)(a) && matches!(a, Action::ActivateAbility { additional_costs, .. } if additional_costs.contains(&AdditionalCostPayment::ActivationX(2))));
    assert!(s.pending_choice.is_some(), "which creature card");
    let choosing = |a: &Action| matches!(a, Action::SubmitResolutionChoice { .. });
    assert_eq!(offered(&s, &cards, choosing), ["Grizzly Bears"]);
    let bears = cards[1].1.to_string();
    let s = act(s, "Grizzly Bears", |a| choosing(a) && format!("{a:?}").contains(&bears));
    let down: Vec<_> = s.objects.iter().filter(|o| o.zone.is_battlefield() && o.id != aerostat).map(|o| o.card_id).collect();
    assert_eq!(down, [registry().card_id_by_name("Grizzly Bears").unwrap()]);
}

/// "Each creature with mana value equal to the number of +1/+1 counters".
#[test]
fn necroplasm_destroys_one_mana_value() {
    let (mut s, cards) = table(&["Ornithopter", "Llanowar Elves", "Grizzly Bears", "Centaur Courser"], Zone::Battlefield);
    let necroplasm = put(&mut s, "Necroplasm", Zone::Battlefield, 0);
    s.objects.get_mut(necroplasm).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
    for p in [0, 1] { put(&mut s, "Forest", Zone::Library(p), p); }
    while s.turn.turn_number == 3 {
        let legal = legal_actions(&s, registry());
        let next = legal.iter().find(|a| a.is_pass()).or(legal.first()).expect("the game goes on").clone();
        s = step(s, next, registry()).0;
    }
    let left: Vec<_> = cards.iter().filter(|c| s.objects.get(c.1).is_some_and(|o| o.zone.is_battlefield())).map(|c| c.0).collect();
    assert_eq!(left, ["Ornithopter", "Llanowar Elves", "Centaur Courser"]);
}

/// "Target 1/1 creature"; "each 1/1 creature you control".
#[test]
fn a_one_one_has_a_power_of_one() {
    for (name, ability) in [("Pendelhaven", 1), ("Aegis of the Meek", 0)] {
        let (mut s, cards) = table(&SMALL, Zone::Battlefield);
        let id = put(&mut s, name, Zone::Battlefield, 0);
        assert_eq!(offered(&s, &cards, activates(id, ability)), ["Llanowar Elves"], "{name}");
    }
    let (mut s, cards) = table(&SMALL, Zone::Battlefield);
    let elder = put(&mut s, "Pendelhaven Elder", Zone::Battlefield, 0);
    let s = act(s, "Pendelhaven Elder", activates(elder, 0));
    assert_eq!(size(&s, &cards), [(0, 1), (2, 3), (2, 1)]);
}

/// Bess and Sigil Captain wait for a 1/1 creature to enter.
#[test]
fn only_a_one_one_that_enters_counts() {
    for (creature, counts) in SMALL.into_iter().zip([0, 1, 0]) {
        let (s, bess) = table(&["Bess, Soul Nourisher"], Zone::Battlefield);
        let s = cast(s, creature);
        assert_eq!(s.objects.get(bess[0].1).unwrap().count_counters(CounterKind::PlusOnePlusOne), counts, "{creature}");

        let (mut s, _) = table(&["Sigil Captain"], Zone::Battlefield);
        let id = put(&mut s, creature, Zone::Hand(0), 0);
        let action = legal_actions(&s, registry()).into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id)).unwrap();
        s = step(s, action, registry()).0;
        while s.stack.iter().any(|e| e.is_spell()) { s = step(s, Action::PassPriority, registry()).0; }
        assert_eq!(s.stack.iter().filter(|e| e.is_triggered()).count(), counts as usize, "{creature}");
    }
}

/// "Each nonland permanent that's not historic": no artifact, legendary
/// permanent or Saga (CR 700.6).
#[test]
fn desynchronization_leaves_what_is_historic() {
    let names = ["Bonesplitter", "Ornithopter", "Isamaru, Hound of Konda", "History of Benalia", "Forest", "Grizzly Bears", "Glorious Anthem"];
    let (s, cards) = table(&names, Zone::Battlefield);
    let s = cast(s, "Desynchronization");
    let left: Vec<_> = cards.iter().filter(|c| s.objects.get(c.1).is_some_and(|o| o.zone.is_battlefield())).map(|c| c.0).collect();
    assert_eq!(left, names[..5]);
}
