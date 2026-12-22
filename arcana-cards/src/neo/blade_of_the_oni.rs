// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Blade of the Oni — `{1}{B}` 3/1 Artifact Creature — Equipment Demon with Menace.
//!
//! * Menace (keyword).
//! * "Equipped creature has base power and toughness 5/5, has menace, and is a
//!   black Demon ..." — Equipment-grant static, not expressible, GAP.
//! * "Reconfigure {2}{B}{B}" — Reconfigure is not a supported KeywordAbility and
//!   the attach/unattach activated ability shape is not demonstrated, GAP.

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Blade of the Oni");
    let equipment = reg.interner_mut().intern("Equipment");
    let demon = reg.interner_mut().intern("Demon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    subtypes.0.insert(demon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };

    // GAP: equipped-creature static buff (base 5/5, menace, black Demon).
    // GAP: Reconfigure {2}{B}{B} — keyword not supported.
    reg.register(CardDefinition::new(name, chars))
}
