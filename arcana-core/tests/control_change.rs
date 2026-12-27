// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5cx: a creature can't attack, or pay a {T} cost, unless its controller
//! has controlled it continuously since their most recent turn began
//! (CR 302.6). Only entering the battlefield used to start that count, so a
//! stolen creature attacked at once, and one given back at end of turn could
//! be tapped by its owner in the same step.

use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::legal_actions::legal_attack_declaration;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::state::GameState;
use arcana_core::types::{PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

/// A 2/2 that `owner` has controlled since before this turn.
fn settled(s: &mut GameState, owner: PlayerId, keywords: Vec<KeywordAbility>) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, Zone::Battlefield, 0, Characteristics {
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords,
        ..Default::default()
    }));
    id
}

fn can_attack(s: &GameState, id: ObjectId, defender: PlayerId) -> bool {
    let mut s = s.clone();
    s.enter_declare_attackers();
    let attack = [AttackerDeclaration { attacker: id, defending: DefendingEntity::Player(defender) }];
    legal_attack_declaration(&s, 0, &attack).is_some()
}

fn sick(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).unwrap().status.summoning_sick
}

#[test]
fn a_creature_taken_this_turn_cannot_attack() {
    for eot in [false, true] {
        let mut s = GameState::new(2, 0);
        let theirs = settled(&mut s, 1, vec![]);
        let quick = settled(&mut s, 1, vec![KeywordAbility::Haste]);
        for target in [theirs, quick] {
            if eot { Effect::ChangeControlEot { target, new_controller: 0 } }
            else { Effect::ChangeControl { target, new_controller: 0 } }.execute(&mut s);
            assert_eq!(s.objects.get(target).unwrap().controller, 0);
        }
        assert!(!can_attack(&s, theirs, 1), "until end of turn: {eot}");
        assert!(can_attack(&s, quick, 1), "haste, until end of turn: {eot}");
    }
}

/// Control that ends starts the owner's count again: they have not had it
/// since their turn began.
#[test]
fn a_creature_given_back_is_newly_controlled_too() {
    let mut s = GameState::new(2, 0);
    let c = settled(&mut s, 1, vec![]);
    Effect::ChangeControl { target: c, new_controller: 0 }.execute(&mut s);
    s.objects.get_mut(c).unwrap().status.summoning_sick = false; // player 0 untapped with it
    Effect::ChangeControl { target: c, new_controller: 1 }.execute(&mut s);
    assert!(sick(&s, c));
}

/// An effect that gives control to the player who has it changes nothing.
#[test]
fn control_that_does_not_change_is_not_new() {
    let mut s = GameState::new(2, 0);
    let c = settled(&mut s, 0, vec![]);
    Effect::ChangeControl { target: c, new_controller: 0 }.execute(&mut s);
    Effect::ChangeControlEot { target: c, new_controller: 0 }.execute(&mut s);
    assert!(can_attack(&s, c, 1));
}
