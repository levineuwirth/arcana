// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rhox Pummeler — `{5}{G}` 6/3 Creature — Rhino Soldier.
//! "This creature enters with a shield counter on it."
//! "This creature has trample as long as it has a shield counter on it."
//!
//! The conditional "has trample as long as it has a shield counter"
//! static is GAP'd — a counter-gated continuous keyword grant isn't
//! expressible with the demonstrated primitives.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rhox Pummeler");
    let rhino = reg.interner_mut().intern("Rhino");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(rhino);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            // "enters with a shield counter on it"
            .with_enters_with(EntersWithSpec::Counters { kind: CounterKind::Shield, count: 1 }),
        // GAP: static "has trample as long as it has a shield counter on it"
        // — a counter-gated continuous keyword grant isn't expressible.
    )
}
