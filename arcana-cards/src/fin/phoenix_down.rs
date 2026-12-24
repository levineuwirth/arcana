// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Phoenix Down — `{W}` Artifact.
//! "`{1}{W}`, `{T}`, Exile this artifact: Choose one —
//! • Return target creature card with mana value 4 or less from your graveyard
//!   to the battlefield tapped.
//! • Exile target Skeleton, Spirit, or Zombie."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Phoenix Down");
    let skeleton = reg.interner_mut().intern("Skeleton");
    let spirit = reg.interner_mut().intern("Spirit");
    let zombie = reg.interner_mut().intern("Zombie");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    let cost = ActivationCost {
        mana_cost: ManaCost::parse("{1}{W}").expect("valid cost"),
        tap: true,
        exile_self: true,
        ..ActivationCost::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{W}, {T}, Exile this artifact: Return target creature card with mana value 4 or less from your graveyard to the battlefield tapped."
                    .into(),
                cost: cost.clone(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::creature().with_max_cmc(4),
                    }
                    .owned_by(ControllerConstraint::You),
                    count: TargetCount::Exactly(1),
                    controller: Some(ControllerConstraint::You),
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: mode_reanimate,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{W}, {T}, Exile this artifact: Exile target Skeleton, Spirit, or Zombie."
                    .into(),
                cost,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent()
                            .with_subtypes_any(vec![skeleton, spirit, zombie]),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: mode_exile_undead,
            }),
    )
}

fn mode_reanimate(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ReturnFromGraveyardAs {
        target: *id,
        controller: Some(ctx.controller),
        tapped: true,
        transformed: false,
        counters: vec![],
        becomes: Vec::new(),
    }]
}

fn mode_exile_undead(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ExilePermanent { target: *id }]
}
