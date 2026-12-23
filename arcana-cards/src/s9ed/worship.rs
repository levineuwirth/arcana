// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Worship — `{3}{W}` enchantment. "If you control a creature, damage
//! that would reduce your life total to less than 1 reduces it to 1
//! instead."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldDealDamage` replacement on damage to
//! its controller (`TargetFilter::PlayerIs`) with
//! `ReplacementKind::DamageLifeFloor { floor: 1 }`; the "if you
//! control a creature" half lives on
//! `state_gate: Some(conditions::controls_a_creature)`. Lasts while
//! the enchantment is on the battlefield.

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
    let name = reg.interner_mut().intern("Worship");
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
                    source_filter: ObjectFilter::default(),
                    target_filter: TargetFilter::PlayerIs(ControllerConstraint::You),
                    combat: None,
                },
                kind: ReplacementKind::DamageLifeFloor { floor: 1 },
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: Some(conditions::controls_a_creature),
            }),
    )
}
