// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Harmless Offering — `{2}{R}` sorcery, "Target opponent gains control of
//! target permanent you control."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Harmless Offering");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target opponent gains control of target permanent you control.".into(),
            target_requirements: vec![
                TargetRequirement::target_opponent(),
                TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent().controlled_by(ControllerConstraint::You),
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

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(opp_target) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let opponent = match opp_target {
        TargetChoice::Player(p) => *p,
        TargetChoice::Object(_) | TargetChoice::ObjectOrPlayer(_) => return Vec::new(),
    };
    let Some(perm_target) = entry.targets.targets.get(1) else {
        return Vec::new();
    };
    let permanent = match perm_target {
        TargetChoice::Object(id) => *id,
        TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => return Vec::new(),
    };
    vec![Effect::ChangeControl {
        target: permanent,
        new_controller: opponent,
    }]
}
