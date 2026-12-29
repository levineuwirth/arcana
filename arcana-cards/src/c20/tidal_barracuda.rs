// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tidal Barracuda — `{3}{U}` 3/4 Fish (blue).
//! "Any player may cast spells as though they had flash.
//!  Your opponents can't cast spells during your turn."
//!
//! The first line is left out (GAP).

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tidal Barracuda");
    let fish = reg.interner_mut().intern("Fish");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(fish);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    // GAP: "Any player may cast spells as though they had flash." — static
    // timing-permission grant, not expressible.
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::spell_cast_limit(
            NULL_OBJECT_ID,
            ObjectFilter::default(),
            ControllerConstraint::Opponent,
            0,
            Duration::WhileControllerTurn,
        ),
    ]))
}
