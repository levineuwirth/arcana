// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Refute Destiny — `{1}{W}` sorcery, "Exile target creature or planeswalker
//! that's green or blue. Surveil 1."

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
    let name = reg.interner_mut().intern("Refute Destiny");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Exile target creature or planeswalker that's green or blue. Surveil 1.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(ObjectFilter {
                    types_any: Some(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER)),
                    custom: Some(is_green_or_blue),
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

fn is_green_or_blue(obj: &GameObject, state: &GameState) -> bool {
    let colors = state
        .characteristics_view(obj.id)
        .map(|c| c.colors)
        .unwrap_or(obj.characteristics.colors);
    (colors.0 & (ColorSet::GREEN | ColorSet::BLUE)) != 0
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
        Effect::ExilePermanent { target: *id },
        Effect::Surveil {
            player: entry.controller,
            count: 1,
        },
    ]
}
