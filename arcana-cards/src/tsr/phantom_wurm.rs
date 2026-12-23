// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Phantom Wurm — `{4}{G}{G}` 2/0 Wurm Spirit.
//! "This creature enters with four +1/+1 counters on it."
//! "If damage would be dealt to this creature, prevent that damage.
//!  Remove a +1/+1 counter from this creature."
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Phantom Wurm");
    let wurm = reg.interner_mut().intern("Wurm");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wurm);
    subtypes.0.insert(spirit);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(0)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::PlusOnePlusOne,
                count: 4,
            }),
        // GAP: static damage-prevention shield ("if damage would be dealt to
        // this creature, prevent it and remove a +1/+1 counter") — the
        // self-installing replacement-with-counter-removal (Phantom keyword)
        // is not expressible from a trigger/activated effect.
    )
}
