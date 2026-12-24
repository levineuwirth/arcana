// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Trade the Helm — `{4}{U}` sorcery.
//! "Exchange control of target artifact or creature you control and target
//! artifact or creature an opponent controls."
//! "Cycling {2}"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Trade the Helm");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Cycling(
            ManaCost::parse("{2}").expect("valid cost"),
        )],
        ..Default::default()
    };
    let artifact_or_creature = TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE);
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Exchange control of target artifact or creature you control and target artifact or creature an opponent controls.".into(),
            target_requirements: vec![
                TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent()
                            .with_types_any(artifact_or_creature)
                            .controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                },
                TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent()
                            .with_types_any(artifact_or_creature)
                            .controlled_by(ControllerConstraint::Opponent),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                },
            ],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let (Some(TargetChoice::Object(id_a)), Some(TargetChoice::Object(id_b))) =
        (entry.targets.targets.first(), entry.targets.targets.get(1))
    else {
        return Vec::new();
    };
    // CR 701.10a: if either target is no longer on the battlefield (or became
    // illegal and was masked to ILLEGAL_TARGET_ID), the entire exchange fails.
    let (Some(obj_a), Some(obj_b)) = (
        state.objects.get(*id_a).filter(|o| o.zone.is_battlefield()),
        state.objects.get(*id_b).filter(|o| o.zone.is_battlefield()),
    ) else {
        return Vec::new();
    };
    let ctrl_a = obj_a.controller;
    let ctrl_b = obj_b.controller;
    if ctrl_a == ctrl_b {
        return Vec::new();
    }
    vec![
        Effect::ChangeControl {
            target: *id_a,
            new_controller: ctrl_b,
        },
        Effect::ChangeControl {
            target: *id_b,
            new_controller: ctrl_a,
        },
    ]
}
