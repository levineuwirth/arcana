// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Break Under Pressure — `{2}{B}` instant.
//! "Target opponent sacrifices a creature or planeswalker with the greatest
//! mana value among creatures and planeswalkers they control. You gain 2 life."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Break Under Pressure");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target opponent sacrifices a creature or planeswalker with the greatest mana \
                   value among creatures and planeswalkers they control. You gain 2 life."
                .into(),
            target_requirements: vec![TargetRequirement::target_opponent()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(opp)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let base = ObjectFilter::permanent()
        .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER))
        .controlled_by(ControllerConstraint::Player(*opp));
    let max_mv = script::max_cmc_of(state, &base, entry.controller);
    vec![
        Effect::Sacrifice {
            player: *opp,
            filter: base.with_exact_cmc(max_mv),
            count: 1,
        },
        Effect::GainLife {
            player: entry.controller,
            amount: 2,
        },
    ]
}
