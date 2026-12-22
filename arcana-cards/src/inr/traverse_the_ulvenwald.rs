// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Traverse the Ulvenwald — `{G}` sorcery.
//! Search your library for a basic land card, reveal it, put it into your hand,
//! then shuffle.
//! Delirium — If there are four or more card types among cards in your
//! graveyard, instead search your library for a creature or land card, reveal
//! it, put it into your hand, then shuffle.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Traverse the Ulvenwald");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for a basic land card, reveal it, put it into your hand, \
                   then shuffle. Delirium — If there are four or more card types among cards in \
                   your graveyard, instead search your library for a creature or land card, \
                   reveal it, put it into your hand, then shuffle."
                .into(),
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
    let filter = if script::distinct_card_types_in_graveyard(state, entry.controller) >= 4 {
        ObjectFilter::new().with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::LAND))
    } else {
        ObjectFilter::new()
            .with_types(TypeLine::LAND.into())
            .with_supertypes(SupertypeSet(SupertypeSet::BASIC))
    };
    vec![Effect::TutorToHand {
        player: entry.controller,
        filter,
        reveal: true,
    }]
}
