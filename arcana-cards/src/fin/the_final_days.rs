// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Final Days — `{2}{B}{B}` Sorcery.
//! Create two tapped 2/2 black Horror creature tokens. If this spell was cast
//! from a graveyard, instead create X of those tokens, where X is the number
//! of creature cards in your graveyard.
//! Flashback `{4}{B}{B}`.

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Final Days");
    let _horror = reg.interner_mut().intern("Horror");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{4}{B}{B}").expect("valid cost"),
        )],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Create two tapped 2/2 black Horror creature tokens. If this spell was cast from a graveyard, instead create X of those tokens, where X is the number of creature cards in your graveyard.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let horror = reg
        .interner()
        .lookup("Horror")
        .expect("Horror interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horror);

    let token = TokenDefinition {
        name: horror,
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![],
        abilities: vec![],
    };

    let is_copy = state.objects.get(entry.id).is_some_and(|o| o.is_spell_copy);
    let count = if entry.cast_from_zone.is_graveyard() && !is_copy {
        script::graveyard_matching(
            state,
            &ObjectFilter::creature(),
            entry.controller,
            entry.controller,
        )
    } else {
        2
    };

    (0..count)
        .map(|_| Effect::CreateTokenTapped {
            controller: entry.controller,
            token: token.clone(),
        })
        .collect()
}
