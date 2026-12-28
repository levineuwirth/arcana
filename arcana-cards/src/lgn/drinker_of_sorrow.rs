// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Drinker of Sorrow — `{2}{B}` 5/3 Horror.
//!
//! Oracle:
//! * This creature can't block. — a printed static.
//! * Whenever this creature deals combat damage, sacrifice a permanent.
//!
//! The combat-damage trigger is GAP'd: `TriggerCondition::DamageDealt`
//! matches its source by filter, not by the trigger's own id, so it cannot
//! be scoped to "this creature deals combat damage" without firing for every
//! creature. A faithful 5/3 Horror body with its can't-block static is
//! registered.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Drinker of Sorrow");
    let horror = reg.interner_mut().intern("Horror");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horror);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    // "This creature can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "Whenever this creature deals combat damage, sacrifice a
    //       permanent." — DamageDealt cannot be scoped to the source's own id.
    reg.register(
        CardDefinition::new(name, chars).with_static(cant_block),
    )
}
