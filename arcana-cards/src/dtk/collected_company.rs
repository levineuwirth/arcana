// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Collected Company — `{3}{G}` Instant (Dragons of Tarkir).
//! "Look at the top six cards of your library. Put up to two creature cards
//! with mana value 3 or less from among them onto the battlefield. Put the
//! rest on the bottom of your library in any order."
//!
//! Note: the unchosen looked-at cards use the engine's standard
//! `DigRest::BottomRandom` approximation for "in any order".

use arcana_core::effects::{DigDest, DigRest, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Collected Company");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Look at the top six cards of your library. Put up to two creature cards with mana value 3 or less from among them onto the battlefield. Put the rest on the bottom of your library in any order."
                .into(),
            target_requirements: Vec::new(),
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
    vec![Effect::DigTopNTo {
        player: entry.controller,
        count: 6,
        filter: Some(ObjectFilter::creature().with_max_cmc(3)),
        min: 0,
        max: 2,
        dest: DigDest::Battlefield,
        rest: DigRest::BottomRandom,
    }]
}
