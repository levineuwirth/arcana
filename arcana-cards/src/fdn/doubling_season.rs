// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Doubling Season — `{4}{G}` enchantment.
//! "If an effect would create one or more tokens under your control, it creates
//! twice that many of those tokens instead.
//! If an effect would put one or more counters on a permanent you control, it
//! puts twice that many of those counters on that permanent instead."

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    CounterKindFilter, ReplacementCondition, ReplacementDuration, ReplacementEffect,
    ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Doubling Season");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacements(vec![
                ReplacementEffect {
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
                },
                ReplacementEffect {
                    source: NULL_OBJECT_ID,
                    id: 0,
                    condition: ReplacementCondition::WouldPlaceCounters {
                        object_filter: ObjectFilter::permanent()
                            .controlled_by(ControllerConstraint::You),
                        kinds: CounterKindFilter::Any,
                    },
                    kind: ReplacementKind::MultiplyCounters(2),
                    is_self_replacement: false,
                    duration: ReplacementDuration::WhileSourceOnBattlefield,
                    state_gate: None,
                },
            ]),
    )
}
