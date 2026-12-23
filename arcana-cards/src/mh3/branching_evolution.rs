// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Branching Evolution — `{2}{G}` enchantment.
//! "If one or more +1/+1 counters would be put on a creature you control,
//! twice that many +1/+1 counters are put on that creature instead."
//!
//! Implementation: the card declares a replacement effect that doubles
//! +1/+1 counters placed on creatures you control.

use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    CounterKindFilter, ReplacementCondition, ReplacementDuration, ReplacementEffect,
    ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Branching Evolution");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldPlaceCounters {
                    object_filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                    kinds: CounterKindFilter::Only(CounterKind::PlusOnePlusOne),
                },
                kind: ReplacementKind::MultiplyCounters(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    )
}
