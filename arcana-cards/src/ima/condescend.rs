// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Condescend — `{X}{U}` instant.
//! "Counter target spell unless its controller pays {X}. Scry 2."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Condescend");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Counter target spell unless its controller pays {X}. Scry 2.".into(),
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

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(stack_id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let x = entry.x_value.unwrap_or(0);
    let cost = ManaCost::empty().with_generic_delta(x.min(i32::MAX as u32) as i32);
    vec![
        Effect::CounterUnlessPays {
            target: *stack_id,
            cost,
        },
        Effect::Scry {
            player: entry.controller,
            count: 2,
        },
    ]
}
