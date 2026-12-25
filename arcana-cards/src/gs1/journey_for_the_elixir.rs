// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Journey for the Elixir — `{2}{G}` sorcery. "Search your library and
//! graveyard for a basic land card and a card named Jiang Yanggu, reveal
//! them, put them into your hand, then shuffle."
//!
//! GAP: only the library is searched, not the graveyard.

use arcana_core::effects::{Effect, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Journey for the Elixir");
    let _yanggu = reg.interner_mut().intern("Jiang Yanggu");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library and graveyard for a basic land card and a card named Jiang Yanggu, reveal them, put them into your hand, then shuffle.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let to_hand = SearchTo::Hand { reveal: true };
    let basic_land = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC));
    let mut find = vec![SearchFor::up_to(1, basic_land, to_hand)];
    // `name: None` would match every card.
    if let Some(yanggu) = reg.interner().lookup("Jiang Yanggu") {
        let named = ObjectFilter { name: Some(yanggu), ..ObjectFilter::default() };
        find.push(SearchFor::up_to(1, named, to_hand));
    }
    // GAP: the graveyard is not searched.
    vec![Effect::SearchLibrary { player: entry.controller, find, different_names: false }]
}
