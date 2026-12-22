// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A cast's label tells apart the casts a player chooses between (roadmap
//! A1.5gx). The web client shows actions by label and merges equal ones,
//! and it splits a card's casts on the part of the label before the
//! targets, so two casts of one card that differ in mode, face, kicker or
//! in being free must differ there. Ways to pay one cast share a label on
//! purpose.
use std::collections::{BTreeMap, BTreeSet};

use arcana_core::actions::{Action, AdditionalCostPayment, CastModifier};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::render::render_action;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

/// Player 0 in their first main phase with `mana` of each color floating
/// and ten Mountains in each library.
fn table(r: &CardRegistry, mana: u32) -> GameState {
    let mut s = GameState::new(2, 20261222);
    s.turn.active_player = 0;
    s.turn.turn_number = 2;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..10 { add(&mut s, r, p, "Mountain", Zone::Library(p)); }
    }
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, mana, 0);
    }
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(owner) = zone {
        s.player_mut(owner).library_top_to_bottom.insert(0, id);
    }
    id
}

/// What the player chooses about a cast, apart from how it is paid.
fn choice(a: &Action) -> String {
    let Action::CastSpell { modes, targets, x_value, additional_costs, cast_modifier, .. } = a
        else { unreachable!() };
    let kicked = additional_costs.iter().any(|c| matches!(c, AdditionalCostPayment::Kicker));
    format!("{modes:?} {targets:?} {x_value:?} {kicked} {cast_modifier:?}")
}

/// The label before its targets, as the web client cuts it.
fn head(label: &str) -> &str { label.split(" → ").next().unwrap() }

/// Label by choice, for every cast of `card` on offer.
fn casts(s: &GameState, r: &CardRegistry, card: ObjectId) -> BTreeMap<String, String> {
    legal_actions(s, r).iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card))
        .map(|a| (choice(a), render_action(a, s, r)))
        .collect()
}

fn one_label_per_choice(by_choice: &BTreeMap<String, String>, at_least: usize) {
    assert!(by_choice.len() >= at_least, "the fixture offers {at_least} choices: {by_choice:?}");
    let labels: BTreeSet<&str> = by_choice.values().map(String::as_str).collect();
    assert_eq!(labels.len(), by_choice.len(), "one label per choice: {by_choice:?}");
}

/// Slagstorm's two modes have no target between them. Both read "Cast
/// Slagstorm", and the browser offered only the first.
#[test]
fn the_modes_of_an_untargeted_modal_spell_have_different_labels() {
    let r = registry();
    let mut s = table(&r, 3);
    let slag = add(&mut s, &r, 0, "Slagstorm", Zone::Hand(0));
    let by_choice = casts(&s, &r, slag);
    one_label_per_choice(&by_choice, 2);
    let heads: BTreeSet<&str> = by_choice.values().map(|l| head(l)).collect();
    assert_eq!(heads.len(), 2, "the modes differ before any target: {heads:?}");
    assert!(by_choice.values().any(|l| l.contains("each creature")),
        "a mode is named by its text: {by_choice:?}");
}

/// Heart's Desire has no target either, so the Adventure and the creature
/// were one label.
#[test]
fn an_adventure_and_its_creature_have_different_labels() {
    let r = registry();
    let mut s = table(&r, 3);
    let beast = add(&mut s, &r, 0, "Lovestruck Beast", Zone::Hand(0));
    let by_choice = casts(&s, &r, beast);
    one_label_per_choice(&by_choice, 2);
    let labels: BTreeSet<&str> = by_choice.values().map(String::as_str).collect();
    assert!(labels.contains("Cast Lovestruck Beast"), "{labels:?}");
    assert!(labels.contains("Cast Heart's Desire"), "the Adventure is cast by its own name: {labels:?}");
}

#[test]
fn a_kicked_cast_and_the_unkicked_one_have_different_labels() {
    let r = registry();
    let mut s = table(&r, 3);
    let kavu = add(&mut s, &r, 0, "Kavu Aggressor", Zone::Hand(0));
    let by_choice = casts(&s, &r, kavu);
    one_label_per_choice(&by_choice, 2);
    assert!(by_choice.values().any(|l| l == "Cast Kavu Aggressor (kicked)"), "{by_choice:?}");
}

/// Once Upon a Time is free as the first spell of the game and can still
/// be paid for; the two casts were one label.
#[test]
fn a_free_cast_and_the_paid_one_have_different_labels() {
    let r = registry();
    let mut s = table(&r, 3);
    let once = add(&mut s, &r, 0, "Once Upon a Time", Zone::Hand(0));
    let by_choice = casts(&s, &r, once);
    one_label_per_choice(&by_choice, 2);
    let free: Vec<&String> = by_choice.iter()
        .filter(|(c, _)| c.contains("WithoutPayingManaCost")).map(|(_, l)| l).collect();
    assert_eq!(free.len(), 1, "{by_choice:?}");
    assert!(free[0].contains("without paying its mana cost"), "{free:?}");
    let _ = CastModifier::None;
}

/// The control: a spell with one way to be cast keeps the label it had,
/// and paying it another way does not change the label.
#[test]
fn a_plain_cast_keeps_its_label() {
    let r = registry();
    let mut s = table(&r, 3);
    let bolt = add(&mut s, &r, 0, "Lightning Bolt", Zone::Hand(0));
    let labels: BTreeSet<String> = casts(&s, &r, bolt).into_values().collect();
    assert!(labels.contains("Cast Lightning Bolt → P1"), "{labels:?}");
    assert!(labels.iter().all(|l| head(l) == "Cast Lightning Bolt"), "{labels:?}");
}
