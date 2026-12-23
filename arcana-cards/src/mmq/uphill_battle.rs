// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Uphill Battle — `{2}{R}` enchantment. "Creatures played by your
//! opponents enter tapped."
//!
//! Implementation: the card declares a `WouldEnterBattlefield` /
//! `EtbTapped` replacement effect scoped to opponent-controlled
//! creatures, lasting while this enchantment is on the battlefield
//! (the Kismet / Frozen Aether pattern).

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Uphill Battle");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldEnterBattlefield {
                    object_filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::Opponent),
                },
                kind: ReplacementKind::EtbTapped,
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
