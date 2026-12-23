// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dreams of Laguna — `{1}{U}` Instant.
//! "Surveil 1, then draw a card. Flashback {3}{U}."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dreams of Laguna");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{3}{U}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "Surveil 1, then draw a card.".into(),
        target_requirements: Vec::new(),
        modal: None,
        effect: resolve,
    }))
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::Surveil {
            player: entry.controller,
            count: 1,
        },
        Effect::DrawCards {
            player: entry.controller,
            count: 1,
        },
    ]
}
