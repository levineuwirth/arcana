// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Protection of the Hekma — `{4}{W}` enchantment. "If a source an
//! opponent controls would deal damage to you, prevent 1 of that
//! damage."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldDealDamage` replacement scoped to
//! opponent-controlled sources with
//! `ReplacementKind::PreventDamageUpTo(1)` (applies per damage event,
//! non-depleting), lasting while the enchantment is on the
//! battlefield.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Protection of the Hekma");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{W}").expect("valid cost")),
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
                    source_filter: ObjectFilter::default()
                        .controlled_by(ControllerConstraint::Opponent),
                    target_filter: TargetFilter::PlayerIs(ControllerConstraint::You),
                    combat: None,
                },
                kind: ReplacementKind::PreventDamageUpTo(1),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
