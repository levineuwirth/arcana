// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Charging Slateback — `{4}{R}` 4/3 Beast.
//! "This creature can't block. Morph {4}{R}."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Charging Slateback");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(beast);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(3)),
        // GAP: Morph {4}{R} — Morph is not in the usable KeywordAbility
        // surface; the face-down cast mechanic is omitted.
        ..Default::default()
    };
    // "This creature can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(cant_block))
}
