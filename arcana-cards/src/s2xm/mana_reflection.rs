// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mana Reflection — `{4}{G}{G}` enchantment. "If you tap a permanent
//! for mana, it produces twice as much of that mana instead."
//!
//! Implementation: the card declares a WouldProduceMana replacement
//! effect (MultiplyMana(2)) scoped to the source's controller, anchored
//! to this enchantment's object id with WhileSourceOnBattlefield duration.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mana Reflection");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldProduceMana {
                    producer_filter: ObjectFilter::default(),
                    player: ControllerConstraint::You,
                },
                kind: ReplacementKind::MultiplyMana(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
