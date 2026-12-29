// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Wanderer — `{3}{W}` legendary planeswalker, starting loyalty 5.
//!
//! Prevent all noncombat damage that would be dealt to you and other
//! permanents you control.
//! −2: Exile target creature with power 4 or greater.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Wanderer");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::PLANESWALKER.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        loyalty: Some(5),
        ..Default::default()
    };


    let power_four = ObjectFilter::creature().with_min_power(4);

    reg.register(
        CardDefinition::new(name, chars)
            .with_replacements(vec![
                ReplacementEffect {
                    source: NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldDealDamage {
                        source_filter: ObjectFilter::default(),
                        target_filter: TargetFilter::PlayerIs(ControllerConstraint::You),
                        combat: Some(false),
                    },
                    kind: ReplacementKind::PreventAllDamage,
                    is_self_replacement: false,
                    duration: ReplacementDuration::WhileSourceOnBattlefield,
                    state_gate: None,
                },
                ReplacementEffect {
                    source: NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldDealDamage {
                        source_filter: ObjectFilter::default(),
                        target_filter: TargetFilter::Permanent(
                            ObjectFilter::permanent()
                                .controlled_by(ControllerConstraint::You)
                                .excluding_source(),
                        ),
                        combat: Some(false),
                    },
                    kind: ReplacementKind::PreventAllDamage,
                    is_self_replacement: false,
                    duration: ReplacementDuration::WhileSourceOnBattlefield,
                    state_gate: None,
                },
            ])
            .with_activated_ability(ActivatedAbilityDef {
                text: "−2: Exile target creature with power 4 or greater.".into(),
                cost: ActivationCost {
                    remove_self_counter: Some((CounterKind::Loyalty, 2)),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(power_four),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: true,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: minus_two_exile,
            }),
    )
}

/// `−2: Exile target creature with power 4 or greater.`
fn minus_two_exile(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ExilePermanent { target: *id }]
}
