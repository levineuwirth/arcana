// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Personal Sanctuary — `{2}{W}` enchantment. "During your turn,
//! prevent all damage that would be dealt to you."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldDealDamage` replacement on damage to
//! its controller (`TargetFilter::PlayerIs`) with `ReplacementKind::PreventAllDamage`;
//! the "during your turn" half lives on
//! `state_gate: Some(conditions::is_your_turn)`. Lasts while the
//! enchantment is on the battlefield.

use arcana_core::conditions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Personal Sanctuary");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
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
                    target_filter: TargetFilter::PlayerIs(ControllerConstraint::You),
                    combat: None,
                },
                kind: ReplacementKind::PreventAllDamage,
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: Some(conditions::is_your_turn),
            }),
    )
}
