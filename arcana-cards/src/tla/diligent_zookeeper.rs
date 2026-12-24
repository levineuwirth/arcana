// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Diligent Zookeeper — `{3}{G}` 4/4 Human Citizen Ally.
//! "Each non-Human creature you control gets +1/+1 for each of its creature
//! types, to a maximum of 10."
//!
//! Ten printed statics, each +1/+1: the Nth applies to a creature with at
//! least N creature types, so a creature gets one for each of its types and
//! never more than ten. They are separate statics because the parts of one
//! static share the first part's answer about which objects it applies to
//! (CR 613.6). A creature that is every creature type is a Human.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{
    is_creature_type, CardId, ColorSet, PtValue, SubtypeSet, TypeLine,
};

const AT_LEAST: [fn(&GameObject, &GameState) -> bool; 10] = [
    has_creature_types::<1>,
    has_creature_types::<2>,
    has_creature_types::<3>,
    has_creature_types::<4>,
    has_creature_types::<5>,
    has_creature_types::<6>,
    has_creature_types::<7>,
    has_creature_types::<8>,
    has_creature_types::<9>,
    has_creature_types::<10>,
];

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Diligent Zookeeper");
    let human = reg.interner_mut().intern("Human");
    let citizen = reg.interner_mut().intern("Citizen");
    let ally = reg.interner_mut().intern("Ally");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(citizen);
    subtypes.0.insert(ally);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    let def = AT_LEAST
        .into_iter()
        .fold(CardDefinition::new(name, chars), |def, enough_types| {
            def.with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                ObjectFilter {
                    custom: Some(enough_types),
                    ..ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You)
                        .without_subtype_sym(human)
                },
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
        });
    reg.register(def)
}

/// Does `creature` have at least `N` creature types now? Asked while its power
/// and toughness are being worked out, the view holds it through layer 6,
/// where its types are settled.
fn has_creature_types<const N: usize>(creature: &GameObject, state: &GameState) -> bool {
    state
        .characteristics_view(creature.id)
        .is_some_and(|c| c.subtypes.iter().filter(|s| is_creature_type(*s)).count() >= N)
}
