// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Wizard's Retort — `{1}{U}{U}` instant. "This spell costs {1} less to
//! cast if you control a Wizard. Counter target spell."

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Wizard's Retort");
    let _ = reg.interner_mut().intern("Wizard");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(SpellAbilityDef {
                text: "This spell costs {1} less to cast if you control a Wizard. \
                       Counter target spell."
                    .into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Spell(ObjectFilter::default()),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                modal: None,
                effect: resolve,
            }),
    )
}

fn cost_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    reg: &CardRegistry,
) -> u32 {
    if conditions::you_control_subtype(state, reg, caster, "Wizard") {
        1
    } else {
        0
    }
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(stack_id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Counter { target: *stack_id }]
}
