// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Light of Day — `{3}{W}` enchantment. "Black creatures can't attack
//! or block."
//!
//! Implementation: one printed static of two restrictions
//! (`ContinuousEffect::filtered_cant_attack` +
//! `ContinuousEffect::filtered_cant_block`) over black creatures (unscoped —
//! all players').

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Light of Day");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    // "Black creatures can't attack or block."
    let restriction = vec![
        ContinuousEffect::filtered_cant_attack(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_colors(ColorSet::black()),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_colors(ColorSet::black()),
            Duration::WhileSourceOnBattlefield,
        ),
    ];
    reg.register(
        CardDefinition::new(name, chars).with_static(restriction),
    )
}
