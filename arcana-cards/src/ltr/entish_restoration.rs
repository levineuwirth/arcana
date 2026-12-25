// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Entish Restoration — `{2}{G}` instant. "Sacrifice a land. Search your
//! library for up to two basic land cards, put them onto the battlefield
//! tapped, then shuffle. If you control a creature with power 4 or
//! greater, instead search for up to three basic land cards…"

use arcana_core::effects::{Condition, Effect, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Entish Restoration");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Sacrifice a land. Search your library for up to two basic land cards, put them onto the battlefield tapped, then shuffle. If you control a creature with power 4 or greater, instead search your library for up to three basic land cards, put them onto the battlefield tapped, then shuffle.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let search = |count| {
        let basic_land = ObjectFilter::new()
            .with_types(TypeLine::LAND.into())
            .with_supertypes(SupertypeSet(SupertypeSet::BASIC));
        Box::new(Effect::SearchLibrary {
            player: entry.controller,
            find: vec![SearchFor::up_to(count, basic_land, SearchTo::Battlefield { tapped: true })],
            different_names: false,
        })
    };
    vec![
        Effect::Sacrifice {
            player: entry.controller,
            filter: ObjectFilter::new().with_types(TypeLine::LAND.into()),
            count: 1,
        },
        // Checked once the land is gone: it may have been the creature.
        Effect::Conditional {
            condition: Condition::Custom(controls_power_four),
            then: search(3),
            otherwise: Some(search(2)),
        },
    ]
}

/// "If you control a creature with power 4 or greater".
fn controls_power_four(state: &GameState) -> bool {
    let big = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .with_min_power(4);
    state
        .currently_resolving_controller
        .is_some_and(|you| script::count_matching(state, &big, you) > 0)
}
