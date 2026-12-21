// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Woodland Changeling — `{1}{G}` 2/2 Shapeshifter with Changeling.
//! Lorwyn common; a green Shapeshifter that is every creature type
//! simultaneously due to the Changeling ability.
//!
//! # Rules references
//!
//! * CR 702.72 — Changeling. This object is every creature type at
//!   all times. The engine handles the "is every creature type"
//!   property from the keyword; the subtype list in the catalog
//!   reflects only the printed type line (Shapeshifter).

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Woodland Changeling");
    let shapeshifter = reg.interner_mut().intern("Shapeshifter");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shapeshifter);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Changeling],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
