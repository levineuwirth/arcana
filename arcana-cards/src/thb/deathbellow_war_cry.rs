// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Deathbellow War Cry — `{5}{R}{R}{R}` sorcery. "Search your library
//! for up to four Minotaur creature cards with different names, put
//! them onto the battlefield, then shuffle."

use arcana_core::effects::{Effect, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Deathbellow War Cry");
    let _minotaur = reg.interner_mut().intern("Minotaur");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{R}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Search your library for up to four Minotaur creature cards with different names, put them onto the battlefield, then shuffle.".into(),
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
    let minotaur = script::subtype_filter(reg, "Minotaur")
        .with_types(TypeLine::CREATURE.into());
    vec![Effect::SearchLibrary {
        player: entry.controller,
        find: vec![SearchFor::up_to(4, minotaur, SearchTo::Battlefield { tapped: false })],
        different_names: true,
    }]
}
