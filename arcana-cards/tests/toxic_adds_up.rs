// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nc: a creature's total toxic value is the sum of its toxic abilities
//! (CR 702.164b). Before, a toxic ability it got from an effect was lost if
//! it had one with the same number already.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::DamageTarget;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::ManaColor;
use arcana_core::zones::Zone;

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

/// Player 0's main phase.
fn table() -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

fn put(s: &mut GameState, zone: Zone, name: &str) -> ObjectId {
    let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(instantiate_card_object(catalog(), id, 0, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

/// The poison counters player 1 gets when `creature` deals them combat damage.
fn poison(s: &GameState, creature: ObjectId) -> u32 {
    let mut s = s.clone();
    s.deal_damage(creature, DamageTarget::Player(1), 1, true);
    s.players[1].poison_counters
}

/// Casts `name` from player 0's hand at `target`, with any mana it needs, and
/// passes until the stack is empty.
fn cast_at(mut s: GameState, name: &str, target: ObjectId) -> GameState {
    let card = put(&mut s, Zone::Hand(0), name);
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black] {
        for _ in 0..2 { s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
    let cast = legal_actions(&s, catalog()).into_iter().find(|a| matches!(a,
        Action::CastSpell { object_id, targets, .. }
            if *object_id == card && targets.targets.first() == Some(&TargetChoice::Object(target))))
        .unwrap_or_else(|| panic!("{name} can be cast at it"));
    s = step(s, cast, catalog()).0;
    for _ in 0..20 {
        if s.stack.is_empty() { return s; }
        let legal = legal_actions(&s, catalog());
        let pass = legal.iter().find(|a| a.is_pass()).expect("nothing is asked").clone();
        s = step(s, pass, catalog()).0;
    }
    panic!("the stack did not empty");
}

/// Flensing Raptor has toxic 1. Aspirant's Ascent gives toxic 1 until end of
/// turn, Necrogen Communion toxic 2.
#[test]
fn toxic_from_a_spell_or_an_aura_is_added() {
    let mut s = table();
    let raptor = put(&mut s, Zone::Battlefield, "Flensing Raptor");
    assert_eq!(poison(&s, raptor), 1, "its own");
    let s = cast_at(s, "Aspirant's Ascent", raptor);
    assert_eq!(poison(&s, raptor), 2, "with Aspirant's Ascent");
    let s = cast_at(s, "Aspirant's Ascent", raptor);
    assert_eq!(poison(&s, raptor), 3, "with two");
    let s = cast_at(s, "Necrogen Communion", raptor);
    assert_eq!(poison(&s, raptor), 5, "and Necrogen Communion");
}

/// "Equipped creature has toxic 1", with one Prosthetic Injector and with two,
/// on a creature that has toxic 1 and on one that has none.
#[test]
fn toxic_from_equipment_is_added() {
    for (name, own) in [("Flensing Raptor", 1), ("Grizzly Bears", 0)] {
        let mut s = table();
        let creature = put(&mut s, Zone::Battlefield, name);
        for worn in 1..=2 {
            s = resolved(s, "Prosthetic Injector", creature);
            assert_eq!(poison(&s, creature), own + worn, "{name} with {worn}");
        }
    }
}

/// `name` entered as a spell that resolved, then attached to `host`.
fn resolved(mut s: GameState, name: &str, host: ObjectId) -> GameState {
    let card = put(&mut s, Zone::Hand(0), name);
    s.player_mut(0).mana_pool.add(ManaUnit::plain(ManaColor::Blue, NULL_OBJECT_ID));
    let cast = legal_actions(&s, catalog()).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card))
        .unwrap_or_else(|| panic!("{name} can be cast"));
    s = step(s, cast, catalog()).0;
    for _ in 0..20 {
        let legal = legal_actions(&s, catalog());
        if s.stack.is_empty() { break; }
        s = step(s, legal.iter().find(|a| a.is_pass()).expect("nothing is asked").clone(), catalog()).0;
    }
    let equipment = s.objects.iter().filter(|o| o.zone.is_battlefield() && o.attached_to.is_none()
        && o.characteristics.types.is_artifact()).map(|o| o.id).next().expect("it entered");
    Effect::Attach { equipment_or_aura: equipment, target: host }.execute(&mut s);
    s
}

/// A keyword that isn't counted is still had once.
#[test]
fn flying_twice_is_flying_once() {
    let mut s = table();
    let bears = put(&mut s, Zone::Battlefield, "Grizzly Bears");
    for keyword in [KeywordAbility::Flying, KeywordAbility::Flying, KeywordAbility::Toxic(1), KeywordAbility::Toxic(1)] {
        s.add_continuous_effect(ContinuousEffect::grant_keyword(NULL_OBJECT_ID, bears, keyword, Duration::EndOfTurn));
    }
    let has = s.effective_keywords(bears);
    assert_eq!(has.iter().filter(|k| **k == KeywordAbility::Flying).count(), 1);
    assert_eq!(has.iter().filter(|k| **k == KeywordAbility::Toxic(1)).count(), 2);
}
