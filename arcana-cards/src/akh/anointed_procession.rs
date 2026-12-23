// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Anointed Procession — `{3}{W}` enchantment. "If an effect would
//! create one or more tokens under your control, it creates twice
//! that many of those tokens instead."
//!
//! Implementation: the card declares a replacement effect
//! ([`ReplacementCondition::WouldCreateToken`] filtered to tokens
//! created under your control, [`ReplacementKind::MultiplyTokens`]
//! ×2) with [`ReplacementDuration::WhileSourceOnBattlefield`]; the
//! replacement pipeline auto-expires it when the enchantment leaves.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Anointed Procession");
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
                condition: ReplacementCondition::WouldCreateToken {
                    token_filter: ObjectFilter::default()
                        .controlled_by(ControllerConstraint::You),
                },
                kind: ReplacementKind::MultiplyTokens(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
