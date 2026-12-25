// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hour of Promise — `{4}{G}` sorcery. "Search your library for up to two
//! land cards, put them onto the battlefield tapped, then shuffle. Then if
//! you control three or more Deserts, create two 2/2 black Zombie creature
//! tokens."

use arcana_core::effects::{Condition, Effect, SearchFor, SearchTo, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{
    listed_subtype, CardId, ColorSet, PtValue, SmallString, SubtypeSet, TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hour of Promise");
    let _zombie = reg.interner_mut().intern("Zombie");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for up to two land cards, put them onto the battlefield tapped, then shuffle. Then if you control three or more Deserts, create two 2/2 black Zombie creature tokens.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let land = ObjectFilter::new().with_types(TypeLine::LAND.into());
    let zombie = reg.interner().lookup("Zombie").expect("Zombie interned");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);
    let token = TokenDefinition {
        name: zombie,
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![],
        abilities: vec![],
    };
    vec![
        Effect::SearchLibrary {
            player: entry.controller,
            find: vec![SearchFor::up_to(2, land, SearchTo::Battlefield { tapped: true })],
            different_names: false,
        },
        // Checked after the search: a Desert it finds counts.
        Effect::Conditional {
            condition: Condition::Custom(controls_three_deserts),
            then: Box::new(Effect::Sequence(vec![
                Effect::CreateToken { controller: entry.controller, token: token.clone() },
                Effect::CreateToken { controller: entry.controller, token },
            ])),
            otherwise: None,
        },
    ]
}

const DESERT: SmallString = listed_subtype("Desert");

/// "If you control three or more Deserts".
fn controls_three_deserts(state: &GameState) -> bool {
    let desert = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_subtype_sym(DESERT)
        .controlled_by(ControllerConstraint::You);
    state
        .currently_resolving_controller
        .is_some_and(|you| script::count_matching(state, &desert, you) >= 3)
}
