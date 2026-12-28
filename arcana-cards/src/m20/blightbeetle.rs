// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Blightbeetle — `{1}{B}` 1/1 black Insect.
//!
//! * "Protection from green" — a keyword.
//! * "Creatures your opponents control can't have +1/+1 counters put on
//!   them." A static counter-prohibition; no demonstrated effect or
//!   replacement expresses "can't have counters put on", GAP'd.
//!
//! Only the protection is written.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Blightbeetle");
    let insect = reg.interner_mut().intern("Insect");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);

    // GAP: static "creatures your opponents control can't have +1/+1
    // counters put on them" — no counter-prohibition effect available.

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Protection(ProtectionQuality::Color(Color::Green))],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
