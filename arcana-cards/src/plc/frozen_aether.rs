// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Frozen Aether — `{3}{U}` enchantment. "Artifacts, creatures, and
//! lands your opponents control enter tapped."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldEnterBattlefield` /
//! `ReplacementKind::EtbTapped` replacement effect scoped to
//! opponent-controlled artifacts, creatures, and lands, lasting while
//! this enchantment remains on the battlefield (the Kismet pattern).

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Frozen Aether");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldEnterBattlefield {
                    object_filter: ObjectFilter::default()
                        .with_types_any(
                            TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE | TypeLine::LAND),
                        )
                        .controlled_by(ControllerConstraint::Opponent),
                },
                kind: ReplacementKind::EtbTapped,
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
