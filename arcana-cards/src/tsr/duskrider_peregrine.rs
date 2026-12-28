// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Duskrider Peregrine — `{5}{W}` 3/3 Creature — Bird with Flying.
//! "Flying, protection from black
//!  Suspend 3—{1}{W}"
//!
//! Flying and protection from black are keywords. Suspend is not a modeled
//! keyword — GAP'd.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Duskrider Peregrine");
    let bird = reg.interner_mut().intern("Bird");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        // GAP: "Suspend 3—{1}{W}" — the engine has no suspend keyword or
        // time-counter upkeep.
        keywords: vec![
            KeywordAbility::Flying,
            KeywordAbility::Protection(ProtectionQuality::Color(Color::Black)),
        ],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
