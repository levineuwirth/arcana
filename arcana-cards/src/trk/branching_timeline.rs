// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Branching Timeline — `{6}{G}{G}` sorcery.
//!
//! Strange new worlds — Reveal the top X cards of your library, where X is the
//! number of differently named lands you control. Put all permanent cards
//! revealed this way onto the battlefield tapped and the rest on the bottom of
//! your library in a random order.

use std::collections::HashSet;

use arcana_core::effects::{DigDest, DigRest, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Branching Timeline");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{6}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Strange new worlds — Reveal the top X cards of your library, where X is the \
                   number of differently named lands you control. Put all permanent cards \
                   revealed this way onto the battlefield tapped and the rest on the bottom of \
                   your library in a random order."
                .into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn count_differently_named_lands(state: &GameState, you: PlayerId) -> u32 {
    let land_filter = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let mut names = HashSet::new();
    for id in script::ids_matching(state, &land_filter, you) {
        if let Some(view) = state.characteristics_view(id) {
            if view.name != 0 {
                names.insert(view.name);
            }
        }
    }
    names.len() as u32
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let x = count_differently_named_lands(state, entry.controller);
    if x == 0 {
        return Vec::new();
    }
    let permanent_filter = ObjectFilter::new().with_types_any(TypeLine(
        TypeLine::ARTIFACT
            | TypeLine::BATTLE
            | TypeLine::CREATURE
            | TypeLine::ENCHANTMENT
            | TypeLine::LAND
            | TypeLine::PLANESWALKER,
    ));
    vec![Effect::DigTopNTo {
        player: entry.controller,
        count: x,
        filter: Some(permanent_filter),
        min: x,
        max: x,
        dest: DigDest::BattlefieldTapped,
        rest: DigRest::BottomRandom,
    }]
}
