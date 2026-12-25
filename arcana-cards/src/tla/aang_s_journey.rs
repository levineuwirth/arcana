// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Aang's Journey — `{2}` sorcery — Lesson.
//! "Kicker {2} (You may pay an additional {2} as you cast this spell.)
//! Search your library for a basic land card. If this spell was kicked, instead
//! search your library for a basic land card and a Shrine card. Reveal those
//! cards, put them into your hand, then shuffle.
//! You gain 2 life."
//!
//! The Shrine filter also asks for an enchantment (CR 205.3h), so that a card
//! that is every creature type is not taken for a Shrine.

use arcana_core::effects::{Effect, KeywordAbility, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Aang's Journey");
    // Looked up again as the spell resolves.
    let _ = reg.interner_mut().intern("Shrine");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::SORCERY.into(),
        subtypes: SubtypeSet::from_names(reg.interner_mut(), ["Lesson"]),
        keywords: vec![KeywordAbility::Kicker(
            ManaCost::parse("{2}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for a basic land card. If this spell was kicked, \
                   instead search your library for a basic land card and a Shrine card. \
                   Reveal those cards, put them into your hand, then shuffle.\n\
                   You gain 2 life."
                .into(),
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
    let you = entry.controller;
    let to_hand = SearchTo::Hand { reveal: true };
    let basic_land = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC));
    let mut find = vec![SearchFor::up_to(1, basic_land, to_hand)];
    if entry.kicked {
        let shrine = script::subtype_filter(reg, "Shrine")
            .with_types(TypeLine::ENCHANTMENT.into());
        find.push(SearchFor::up_to(1, shrine, to_hand));
    }
    vec![
        Effect::SearchLibrary { player: you, find, different_names: false },
        Effect::GainLife { player: you, amount: 2 },
    ]
}
