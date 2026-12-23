// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Furnace of Rath — `{1}{R}{R}{R}` enchantment. "If a source would
//! deal damage to a permanent or player, it deals double that damage
//! to that permanent or player instead."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldDealDamage` replacement with
//! `ReplacementKind::DoubleDamage`, scoped to ANY source (unfiltered
//! `ObjectFilter`) and any target, lasting while the enchantment is
//! on the battlefield.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Furnace of Rath");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldDealDamage {
                    source_filter: ObjectFilter::default(),
                    target_filter: TargetFilter::AnyTarget,
                    combat: None,
                },
                kind: ReplacementKind::DoubleDamage,
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
