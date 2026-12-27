// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Everlasting Lich — `{2}{B}{B}{B}` 4/0 Zombie.
//! "Everlasting Lich can't block."
//! "Everlasting Lich can't die." (indestructible, can't be sacrificed, and
//!  doesn't die to having 0 toughness).
//!
//! Both lines are pure continuous statics with no trigger word or activation
//! cost. "Can't block" is a printed static; "can't die" is a bespoke
//! replacement static and is GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Everlasting Lich");
    let zombie = reg.interner_mut().intern("Zombie");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(0)),
        ..Default::default()
    };

    // "Everlasting Lich can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: static — "can't die" (bespoke replacement: indestructible +
    // can't-be-sacrificed + ignores 0-toughness SBA; no keyword/Effect form).
    reg.register(CardDefinition::new(name, chars).with_static(cant_block))
}
