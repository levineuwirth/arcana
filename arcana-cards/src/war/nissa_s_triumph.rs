// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nissa's Triumph — `{G}{G}` sorcery. "Search your library for up to
//! two basic Forest cards. If you control a Nissa planeswalker,
//! instead search your library for up to three land cards. Reveal those cards, put
//! them into your hand, then shuffle."

use arcana_core::effects::{Effect, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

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

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let nissa = script::subtype_filter(reg, "Nissa")
        .with_types(TypeLine::PLANESWALKER.into())
        .controlled_by(ControllerConstraint::You);
    let (count, filter) = if script::count_matching(state, &nissa, entry.controller) > 0 {
        (3, ObjectFilter::new().with_types(TypeLine::LAND.into()))
    } else {
        let basic = SupertypeSet(SupertypeSet::BASIC);
        (2, script::subtype_filter(reg, "Forest").with_supertypes(basic))
    };
    vec![Effect::SearchLibrary {
        player: entry.controller,
        find: vec![SearchFor::up_to(count, filter, SearchTo::Hand { reveal: true })],
        different_names: false,
    }]
}
