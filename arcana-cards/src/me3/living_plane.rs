// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Living Plane — `{2}{G}{G}` World Enchantment.
//! "All lands are 1/1 creatures that are still lands."
//!
//! One printed static of two parts: the type in layer 4, and in layer 7b the
//! base 1/1 for the permanents the first part applied to (CR 613.6).

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Living Plane");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        supertypes: SupertypeSet(SupertypeSet::WORLD),
        ..Default::default()
    };
    let lands = ObjectFilter { types: Some(TypeLine::LAND.into()), ..Default::default() };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_add_type(
            NULL_OBJECT_ID, lands.clone(), TypeLine::CREATURE.into(), Duration::WhileSourceOnBattlefield),
        ContinuousEffect::filtered_set_base_pt(
            NULL_OBJECT_ID, lands, 1, 1, Duration::WhileSourceOnBattlefield),
    ]))
}
