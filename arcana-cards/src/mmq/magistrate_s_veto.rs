// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Magistrate's Veto — `{2}{R}` enchantment. "White creatures and
//! blue creatures can't block."
//!
//! Implementation: one printed static of TWO
//! [`ContinuousEffect::filtered_cant_block`] parts — one scoped to white
//! creatures, one to blue creatures (both unscoped by controller).

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Magistrate's Veto");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    // "White creatures and blue creatures can't block."
    let restriction = vec![
        ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_colors(ColorSet::white()),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_colors(ColorSet::blue()),
            Duration::WhileSourceOnBattlefield,
        ),
    ];
    reg.register(
        CardDefinition::new(name, chars).with_static(restriction),
    )
}
