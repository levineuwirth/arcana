// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Urborg, Tomb of Yawgmoth — Legendary Land.
//! "Each land is a Swamp in addition to its other land types."
//!
//! A printed static (CR 604): while Urborg is on the battlefield, every
//! land on the battlefield has the land type Swamp, Urborg included, in
//! layer 4. The card prints no mana ability: a land with the type Swamp
//! has "{T}: Add {B}" (CR 305.6), which the engine derives from the
//! computed land types, so Urborg and every land without a printed
//! Swamp type tap for {B} while it stays. Oracle text from the printed
//! card; not checked against Scryfall, which refuses automated fetches.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Urborg, Tomb of Yawgmoth");
    let swamp = SubtypeSet::from_names(reg.interner_mut(), ["Swamp"]);
    let chars = Characteristics {
        name,
        mana_cost: None,
        colors: ColorSet::new(),
        types: TypeLine::LAND.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    let each_land = ObjectFilter {
        types: Some(TypeLine::LAND.into()),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_add_subtypes(
            NULL_OBJECT_ID, each_land, swamp, Duration::WhileSourceOnBattlefield),
    ]))
}
