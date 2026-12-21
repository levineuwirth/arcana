// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rage into the Valley — `{2}{B}` sorcery.
//! "You draw a card and lose 1 life.
//! Amass Goblins 2."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rage into the Valley");
    let _ = reg.interner_mut().intern("Army");
    let _ = reg.interner_mut().intern("Goblin");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "You draw a card and lose 1 life. Amass Goblins 2.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let army_subtype = reg.interner().lookup("Army").unwrap_or_default();
    let race_subtype = reg.interner().lookup("Goblin").unwrap_or_default();
    vec![
        Effect::DrawCards {
            player: entry.controller,
            count: 1,
        },
        Effect::LoseLife {
            player: entry.controller,
            amount: 1,
        },
        Effect::Amass {
            controller: entry.controller,
            count: 2,
            army_subtype,
            race_subtype,
        },
    ]
}
