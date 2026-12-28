// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Soltari Monk — `{W}{W}` 2/1 white Soltari Monk Cleric.
//!
//! Protection from black.
//! Shadow.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Soltari Monk");
    let soltari = reg.interner_mut().intern("Soltari");
    let monk = reg.interner_mut().intern("Monk");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(soltari);
    subtypes.0.insert(monk);
    subtypes.0.insert(cleric);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![
            KeywordAbility::Shadow,
            KeywordAbility::Protection(ProtectionQuality::Color(Color::Black)),
        ],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
