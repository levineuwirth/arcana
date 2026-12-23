// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Statecraft — `{3}{U}` enchantment. "Prevent all combat damage that
//! would be dealt to and dealt by creatures you control."
//!
//! Implementation: the card declares TWO
//! `ReplacementCondition::WouldDealDamage` replacements with
//! `ReplacementKind::PreventAllDamage` and `combat: Some(true)`:
//! one for combat damage dealt TO creatures you control (any source),
//! one for combat damage dealt BY creatures you control (any target).
//! Both last while the enchantment is on the battlefield.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Statecraft");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacements(vec![
                ReplacementEffect {
                    source: NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldDealDamage {
                        source_filter: ObjectFilter::default(),
                        target_filter: TargetFilter::Permanent(
                            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                        ),
                        combat: Some(true),
                    },
                    kind: ReplacementKind::PreventAllDamage,
                    is_self_replacement: false,
                    duration: ReplacementDuration::WhileSourceOnBattlefield,
                    state_gate: None,
                },
                ReplacementEffect {
                    source: NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldDealDamage {
                        source_filter: ObjectFilter::creature()
                            .controlled_by(ControllerConstraint::You),
                        target_filter: TargetFilter::AnyTarget,
                        combat: Some(true),
                    },
                    kind: ReplacementKind::PreventAllDamage,
                    is_self_replacement: false,
                    duration: ReplacementDuration::WhileSourceOnBattlefield,
                    state_gate: None,
                },
            ]),
    )
}
