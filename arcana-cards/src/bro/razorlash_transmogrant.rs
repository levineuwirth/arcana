// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Razorlash Transmogrant — `{2}` 3/1 Artifact Creature — Zombie.
//! This creature can't block.
//! {4}{B}{B}: Return this card from your graveyard to the battlefield with a
//! +1/+1 counter on it. This ability costs {4} less to activate if an opponent
//! controls four or more nonbasic lands.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, CounterKind, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::script;
use arcana_core::zones::Zone;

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
        CardDefinition::new(name, chars).with_static(cant_block)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}{B}{B}: Return this card from your graveyard to the battlefield with a +1/+1 counter on it. This ability costs {4} less to activate if an opponent controls four or more nonbasic lands.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}{B}{B}").expect("valid cost"),
                    cost_reduction: Some(four_less),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Graveyard,
                is_instant_speed: true,
                face_gate: None,
                effect: return_from_graveyard,
            }),
    )
}

fn four_less(state: &GameState, _source: ObjectId, you: PlayerId, _reg: &CardRegistry) -> u32 {
    let nonbasic_land = ObjectFilter::new().with_types(TypeLine::LAND.into())
        .without_supertypes(SupertypeSet(SupertypeSet::BASIC));
    let lands_of = |p: PlayerId| state.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == p && nonbasic_land.matches(o, state, you))
        .count();
    if script::opponents(state, you).into_iter().any(|p| lands_of(p) >= 4) { 4 } else { 0 }
}

fn return_from_graveyard(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::ReturnFromGraveyardAs { target: ctx.source, controller: None, tapped: false, transformed: false, counters: vec![(CounterKind::PlusOnePlusOne, 1)], becomes: Vec::new() }]
}
