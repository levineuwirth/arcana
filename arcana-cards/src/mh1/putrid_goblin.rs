// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Putrid Goblin — `{1}{B}` 2/2 Zombie Goblin with Persist.
//! When Putrid Goblin dies, if it had no -1/-1 counters on it, return
//! it to the battlefield under its owner's control with a -1/-1 counter.
//! (CR 702.79 — Persist.)
//!
//! # Rules references
//!
//! * CR 702.79 — Persist. When this permanent dies, if it had no -1/-1
//!   counters on it, return it to the battlefield under its owner's
//!   control with a -1/-1 counter on it.
//!
//! Persist is a fully implemented unit-variant keyword; listing
//! `KeywordAbility::Persist` in `keywords` is sufficient — the runtime
//! pipeline handles the return-from-graveyard trigger.

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Putrid Goblin");
    let zombie = reg.interner_mut().intern("Zombie");
    let goblin = reg.interner_mut().intern("Goblin");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);
    subtypes.0.insert(goblin);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Persist],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
