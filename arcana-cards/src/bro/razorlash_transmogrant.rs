// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Razorlash Transmogrant — `{2}` 3/1 Artifact Creature — Zombie.
//! This creature can't block.
//! {4}{B}{B}: Return this card from your graveyard to the battlefield with a
//! +1/+1 counter on it. (The "{4} less if an opponent controls four or more
//! nonbasic lands" cost reduction is GAP'd — no dynamic cost reduction.)

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Razorlash Transmogrant");
    let zombie = reg.interner_mut().intern("Zombie");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    // "This creature can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(cant_block).with_activated_ability(ActivatedAbilityDef {
            text: "{4}{B}{B}: Return this card from your graveyard to the battlefield with a +1/+1 counter on it."
                .into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{4}{B}{B}").expect("valid cost"),
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Graveyard,
            is_instant_speed: true,
            face_gate: None,
            effect: return_with_counter,
        }),
    )
}

fn return_with_counter(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::ReturnFromGraveyardAs {
            target: ctx.source,
            controller: None,
            tapped: false,
            transformed: false,
            counters: vec![(CounterKind::PlusOnePlusOne, 1)],
            becomes: Vec::new(),
        },
    ]
}
