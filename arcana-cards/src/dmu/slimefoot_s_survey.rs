// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Slimefoot's Survey — `{4}{G}` sorcery. "Domain — Search your
//! library for up to two land cards that each have a basic land type,
//! put them onto the battlefield tapped, then shuffle. Look at the top
//! X cards of your library, where X is the number of basic land types
//! among lands you control. Put up to one of them on top of your
//! library and the rest on the bottom of your library in a random
//! order."
//!
//! The second sentence's Domain dig is GAP'd: X counts the lands the
//! search puts onto the battlefield, but a dig's count is fixed before
//! the search happens, and no dig puts its pick back on top of the
//! library. That clause is omitted.

use arcana_core::effects::{Effect, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Slimefoot's Survey");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Domain — Search your library for up to two land cards that each have a basic land type, put them onto the battlefield tapped, then shuffle. Look at the top X cards of your library, where X is the number of basic land types among lands you control. Put up to one of them on top of your library and the rest on the bottom of your library in a random order.".into(),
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
    // GAP: the Domain dig clause ("look at the top X cards … X is the
    // number of basic land types among lands you control") cannot be
    // expressed — X counts the lands this search puts down, but a dig's
    // count is fixed before the search, and no dig keeps a card on top.
    let basic_types = ["Plains", "Island", "Swamp", "Mountain", "Forest"]
        .iter()
        .filter_map(|t| reg.interner().lookup(t))
        .collect();
    let typed_land = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_subtypes_any(basic_types);
    vec![Effect::SearchLibrary {
        player: entry.controller,
        find: vec![SearchFor::up_to(2, typed_land, SearchTo::Battlefield { tapped: true })],
        different_names: false,
    }]
}
