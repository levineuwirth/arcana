// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Traveler — `{G}{U}` */3 Legendary Scout.
//! "Reach, vigilance
//! Strange new worlds — The Traveler's power is equal to the number of
//! differently named lands you control."

use std::collections::HashSet;

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Traveler");
    let scout = reg.interner_mut().intern("Scout");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(scout);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Reach, KeywordAbility::Vigilance],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::self_pt_cda(
            NULL_OBJECT_ID,
            traveler_cda,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn traveler_cda(state: &GameState, source: ObjectId) -> (i32, i32) {
    let Some(you) = state.objects.get(source).map(|o| o.controller) else {
        return (0, 3);
    };
    // Stay inside Layer 1..6 via `script::ids_matching` (which routes through
    // `characteristics_view_through_l6`) rather than calling `characteristics_view`
    // on other objects from inside Layer 7a.
    let land_filter = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let mut names = HashSet::new();
    for id in script::ids_matching(state, &land_filter, you) {
        if let Some(obj) = state.objects.get(id) {
            if obj.characteristics.name != 0 {
                names.insert(obj.characteristics.name);
            }
        }
    }
    (names.len() as i32, 3)
}
