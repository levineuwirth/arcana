// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mistcutter Hydra — `{X}{G}` 0/0 Hydra with Haste.
//!
//! This spell can't be countered.
//! Haste, protection from blue
//! This creature enters with X +1/+1 counters on it.
//!
//! Haste and protection from blue are keywords, "can't be countered" is the
//! `cant_be_countered` characteristic, and the counters are
//! `EntersWithSpec::CountersFromX`.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, Color, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mistcutter Hydra");
    let hydra = reg.interner_mut().intern("Hydra");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(hydra);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(0)),
        keywords: vec![
            KeywordAbility::Haste,
            KeywordAbility::Protection(ProtectionQuality::Color(Color::Blue)),
        ],
        cant_be_countered: true,
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::CountersFromX { kind: CounterKind::PlusOnePlusOne }),
    )
}
