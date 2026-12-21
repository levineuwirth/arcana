// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Exsanguinate — `{X}{B}{B}` sorcery.
//! "Each opponent loses X life. You gain life equal to the life lost this way."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Exsanguinate");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Each opponent loses X life. You gain life equal to the life lost this way.".into(),
                target_requirements: vec![],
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
    let x = entry.x_value.unwrap_or(0);
    if x == 0 {
        return Vec::new();
    }
    let opponents = script::opponents(state, entry.controller);
    let total_lost = x.saturating_mul(opponents.len() as u32);
    let mut effects: Vec<Effect> = opponents
        .into_iter()
        .map(|p| Effect::LoseLife { player: p, amount: x })
        .collect();
    effects.push(Effect::GainLife {
        player: entry.controller,
        amount: total_lost,
    });
    effects
}
