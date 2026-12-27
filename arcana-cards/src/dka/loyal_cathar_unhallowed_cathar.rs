// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Loyal Cathar // Unhallowed Cathar — `{W}{W}` Creature — Human Soldier 2/2.
//!
//! Front face — Loyal Cathar:
//!   Vigilance.
//!   When this creature dies, return it to the battlefield transformed under your
//!     control at the beginning of the next end step.
//!
//! Back face — Unhallowed Cathar — Creature — Zombie Soldier 2/1:
//!   This creature can't block.
//!
//! # GAP
//! - The dies-return happens at once, not "at the beginning of the next end
//!   step".

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration, StaticAbilityDef, push_static_ability};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Loyal Cathar");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    let zombie = reg.interner_mut().intern("Zombie");

    let mut front_subtypes = SubtypeSet::default();
    front_subtypes.0.insert(human);
    front_subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes: front_subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Vigilance],
        ..Default::default()
    };

    // Back face: Unhallowed Cathar — Zombie Soldier 2/1.
    let back_name = reg.interner_mut().intern("Unhallowed Cathar");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(zombie);
    back_subtypes.0.insert(soldier);
    // "This creature can't block."
    let back_static = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceShowsFace(1),
    )];
    let mut back_chars = Characteristics {
        name: back_name,
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes: back_subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    push_static_ability(&mut back_chars, StaticAbilityDef::new(back_static.clone()));
    let back = CardFace {
        name: back_name,
        characteristics: back_chars,
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            .with_static(back_static)
            // Front face: when this dies, return it transformed.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfDies,
                intervening_if: None,
                effect: on_dies_return_transformed,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            // Trigger 1 belongs to the front face only.
            .with_trigger_face_gate(1, 0),
    )
}

fn on_dies_return_transformed(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: returned at once, not at the beginning of the next end step.
    vec![Effect::ReturnFromGraveyardAs {
        target: trig.source,
        controller: Some(trig.controller),
        tapped: false,
        transformed: true,
        counters: Vec::new(),
        becomes: Vec::new(),
    }]
}
