// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Terminal Criticism — `{1}{B}` instant, "Destroy target creature or
//! planeswalker that's blue or red. You gain 1 life."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Terminal Criticism");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Destroy target creature or planeswalker that's blue or red. You gain 1 life."
                .into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(ObjectFilter {
                    types_any: Some(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER)),
                    custom: Some(is_blue_or_red),
                    ..ObjectFilter::default()
                }),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn is_blue_or_red(obj: &GameObject, state: &GameState) -> bool {
    let colors = state
        .characteristics_view(obj.id)
        .map(|c| c.colors)
        .unwrap_or(obj.characteristics.colors);
    (colors.0 & (ColorSet::BLUE | ColorSet::RED)) != 0
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::DestroyPermanent { target: *id },
        Effect::GainLife {
            player: entry.controller,
            amount: 1,
        },
    ]
}
