// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nearheath Stalker — `{4}{R}` 4/1 Vampire Rogue with Undying.
//! When Nearheath Stalker dies, if it had no +1/+1 counters on it,
//! return it to the battlefield under its owner's control with a +1/+1
//! counter. (CR 702.92 — Undying.)
//!
//! # Rules references
//!
//! * CR 702.92 — Undying. When this permanent dies, if it had no +1/+1
//!   counters on it, return it to the battlefield under its owner's
//!   control with a +1/+1 counter on it.
//!
//! Undying is a fully implemented unit-variant keyword; listing
//! `KeywordAbility::Undying` in `keywords` is sufficient — the runtime
//! pipeline handles the return-from-graveyard trigger.

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nearheath Stalker");
    let vampire = reg.interner_mut().intern("Vampire");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vampire);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Undying],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
