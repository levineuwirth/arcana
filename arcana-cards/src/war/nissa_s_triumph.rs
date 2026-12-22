// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nissa's Triumph — `{G}{G}` sorcery. "Search your library for up to
//! two basic Forest cards. If you control a Nissa planeswalker,
//! instead search for up to three land cards. Reveal those cards, put
//! them into your hand, then shuffle."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nissa's Triumph");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for up to two basic Forest cards. If you control a Nissa planeswalker, instead search your library for up to three land cards. Reveal those cards, put them into your hand, then shuffle.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    // The Nissa-conditional upgrade and "basic Forest" specificity are
    // not expressible; emit the base branch as up-to-two land tutors.
    let filter = ObjectFilter::new().with_types(TypeLine::LAND.into());
    vec![
        Effect::TutorToHand {
            player: entry.controller,
            filter: filter.clone(),
            reveal: true,
        },
        Effect::TutorToHand {
            player: entry.controller,
            filter,
            reveal: true,
        },
    ]
}
