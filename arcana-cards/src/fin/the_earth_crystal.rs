// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Earth Crystal — `{2}{G}{G}` Legendary Artifact.
//! Green spells you cast cost `{1}` less to cast.
//! If one or more +1/+1 counters would be put on a creature you control, twice
//! that many +1/+1 counters are put on that creature instead.
//! `{4}{G}{G}`, `{T}`: Distribute two +1/+1 counters among one or two target
//! creatures you control.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::replacement::{
    CounterKindFilter, ReplacementCondition, ReplacementDuration, ReplacementEffect,
    ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Earth Crystal");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ARTIFACT.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::spell_cost_modifier(
                NULL_OBJECT_ID,
                ObjectFilter::new().with_colors(ColorSet::green()),
                ControllerConstraint::You,
                -1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldPlaceCounters {
                    object_filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                    kinds: CounterKindFilter::Only(CounterKind::PlusOnePlusOne),
                },
                kind: ReplacementKind::MultiplyCounters(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}{G}{G}, {T}: Distribute two +1/+1 counters among one or two target creatures you control.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}{G}{G}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Between(1, 2),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: distribute_counters,
            }),
    )
}

fn distribute_counters(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    match ctx.targets.targets.as_slice() {
        [TargetChoice::Object(id)] => vec![Effect::AddCounters {
            target: *id,
            kind: CounterKind::PlusOnePlusOne,
            count: 2,
        }],
        [TargetChoice::Object(first), TargetChoice::Object(second)] => vec![
            Effect::AddCounters {
                target: *first,
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            },
            Effect::AddCounters {
                target: *second,
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            },
        ],
        _ => Vec::new(),
    }
}
