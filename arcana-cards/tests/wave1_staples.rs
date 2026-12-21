// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Targeted regression tests for Wave 1 staples.

use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::types::{PtValue, TypeLine};
use arcana_core::zones::Zone;

#[test]
fn oath_of_kaya_triggers_once_when_opponent_attacks_two_planeswalkers() {
    let mut reg = CardRegistry::new();
    let oath_cid = arcana_cards::war::oath_of_kaya::register(&mut reg);
    let oath_def = reg.get(oath_cid).expect("oath registered");
    let pw_trigger = oath_def
        .triggered_abilities
        .iter()
        .find(|t| t.id == 2)
        .expect("second trigger registered");

    let mut state = GameState::new(2, 0);

    // Player 0 controls Oath of Kaya and two planeswalkers.
    let oath_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        oath_id,
        0,
        Zone::Battlefield,
        oath_cid,
        oath_def.base_characteristics.clone(),
    ));

    let pw1 = state.allocate_object_id();
    let pw2 = state.allocate_object_id();
    for pw in [pw1, pw2] {
        let mut chars = Characteristics::default();
        chars.types = TypeLine::PLANESWALKER.into();
        state
            .objects
            .insert(GameObject::new(pw, 0, Zone::Battlefield, 0, chars));
    }

    // Player 1 controls two creatures, attacking pw1 and pw2 in the same combat.
    let atk1 = state.allocate_object_id();
    let atk2 = state.allocate_object_id();
    for atk in [atk1, atk2] {
        let mut chars = Characteristics::default();
        chars.types = TypeLine::CREATURE.into();
        chars.power = Some(PtValue::Fixed(2));
        chars.toughness = Some(PtValue::Fixed(2));
        state
            .objects
            .insert(GameObject::new(atk, 1, Zone::Battlefield, 0, chars));
    }

    let event = GameEvent::AttacksDeclared {
        attackers: vec![
            AttackerDeclaration {
                attacker: atk1,
                defending: DefendingEntity::Planeswalker(pw1),
            },
            AttackerDeclaration {
                attacker: atk2,
                defending: DefendingEntity::Planeswalker(pw2),
            },
        ],
    };

    let pending = pw_trigger
        .should_fire(&event, oath_id, 0, &state, &reg)
        .expect("Oath of Kaya must trigger when opponent attacks planeswalkers");

    let effects = (pw_trigger.effect)(&state, &pending, &reg);
    assert_eq!(
        effects.len(),
        2,
        "attacking two planeswalkers in the same combat triggers once (2 dmg + 2 life), got {effects:?}"
    );
    assert!(matches!(
        effects[0],
        Effect::DealDamage {
            source,
            target: DamageTarget::Player(1),
            amount: 2,
        } if source == oath_id
    ));
    assert!(matches!(
        effects[1],
        Effect::GainLife {
            player: 0,
            amount: 2,
        }
    ));
}
