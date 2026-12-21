// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Decommission — `{2}{W}` instant.
//! "Destroy target artifact or enchantment.
//! Revolt — If a permanent left the battlefield under your control this turn,
//! you gain 3 life."

use arcana_core::effects::{Condition, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Decommission");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(
        SpellAbilityDef {
            text: "Destroy target artifact or enchantment. Revolt — If a permanent left the battlefield under your control this turn, you gain 3 life.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(ObjectFilter::new().with_types_any(
                    TypeLine(TypeLine::ARTIFACT | TypeLine::ENCHANTMENT),
                )),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        },
    ))
}

fn revolt_for_resolving_controller(state: &GameState) -> bool {
    state
        .currently_resolving_controller
        .is_some_and(|you| script::permanent_left_battlefield_this_turn(state, you))
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    // CR 608.2c: evaluate Revolt AFTER DestroyPermanent executes, so destroying
    // your own non-indestructible artifact/enchantment turns on the life gain.
    vec![
        Effect::DestroyPermanent { target: *id },
        Effect::Conditional {
            condition: Condition::Custom(revolt_for_resolving_controller),
            then: Box::new(Effect::GainLife {
                player: entry.controller,
                amount: 3,
            }),
            otherwise: None,
        },
    ]
}
