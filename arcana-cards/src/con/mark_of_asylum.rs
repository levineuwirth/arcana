// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mark of Asylum — `{1}{W}` enchantment. "Prevent all noncombat
//! damage that would be dealt to creatures you control."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldDealDamage` replacement — any source,
//! target filter "creature you control", `combat: Some(false)`
//! (noncombat only) — with `ReplacementKind::PreventAllDamage`,
//! lasting while the enchantment is on the battlefield.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mark of Asylum");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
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
                    source_filter: ObjectFilter::default(),
                    target_filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    ),
                    combat: Some(false),
                },
                kind: ReplacementKind::PreventAllDamage,
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
