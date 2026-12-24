// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Giantfall — `{1}{R}` instant. "Choose one — Target creature you control
//! deals damage equal to its power to target creature an opponent controls; or
//! destroy target artifact."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Giantfall");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let target = |filter: ObjectFilter| TargetRequirement {
        filter: TargetFilter::Permanent(filter),
        count: TargetCount::Exactly(1),
        controller: None,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Target creature you control deals damage equal to its power \
                       to target creature an opponent controls; or destroy target artifact."
                    .into(),
                target_requirements: vec![],
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Target creature you control deals damage equal to its power \
                                   to target creature an opponent controls."
                                .into(),
                            target_requirements: vec![
                                target(
                                    ObjectFilter::creature()
                                        .controlled_by(ControllerConstraint::You),
                                ),
                                target(
                                    ObjectFilter::creature()
                                        .controlled_by(ControllerConstraint::Opponent),
                                ),
                            ],
                        },
                        ModeClause {
                            text: "Destroy target artifact.".into(),
                            target_requirements: vec![target(
                                ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
                            )],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_bite, mode_destroy]),
    )
}

fn mode_bite(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let targets = &entry.targets.targets;
    let (Some(TargetChoice::Object(mine)), Some(TargetChoice::Object(theirs))) =
        (targets.first(), targets.get(1))
    else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: *mine,
        target: DamageTarget::Object(*theirs),
        amount: script::power_of(state, *mine).max(0) as u32,
    }]
}

fn mode_destroy(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
