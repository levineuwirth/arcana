// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Undercity's Embrace — `{2}{B}` instant.
//! "Target opponent sacrifices a creature of their choice. If you control a
//! creature with power 4 or greater, you gain 4 life."

use arcana_core::effects::{Condition, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Undercity's Embrace");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(
        SpellAbilityDef {
            text: "Target opponent sacrifices a creature of their choice. If you control a creature with power 4 or greater, you gain 4 life.".into(),
            target_requirements: vec![TargetRequirement::target_opponent()],
            modal: None,
            effect: resolve,
        },
    ))
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(opp)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let ferocious = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::Player(entry.controller))
        .with_min_power(4);
    vec![
        Effect::Sacrifice {
            player: *opp,
            filter: ObjectFilter::creature(),
            count: 1,
        },
        Effect::Conditional {
            condition: Condition::ControlPermanentMatching(ferocious),
            then: Box::new(Effect::GainLife {
                player: entry.controller,
                amount: 4,
            }),
            otherwise: None,
        },
    ]
}
