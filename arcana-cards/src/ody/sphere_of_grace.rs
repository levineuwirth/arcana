// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sphere of Grace — `{3}{W}` enchantment. "If a black source would
//! deal damage to you, prevent 2 of that damage."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldDealDamage` replacement scoped to black
//! sources with `ReplacementKind::PreventDamageUpTo(2)` (applies per
//! damage event, non-depleting), lasting while the enchantment is on
//! the battlefield.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sphere of Grace");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldDealDamage {
                    source_filter: ObjectFilter::default().with_colors(ColorSet::black()),
                    target_filter: TargetFilter::PlayerIs(ControllerConstraint::You),
                    combat: None,
                },
                kind: ReplacementKind::PreventDamageUpTo(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
