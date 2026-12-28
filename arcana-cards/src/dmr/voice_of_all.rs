// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Voice of All — `{2}{W}{W}` 2/2 white Angel.
//!
//! Oracle:
//! * Flying.
//! * "As this creature enters, choose a color."
//! * "This creature has protection from the chosen color."
//!
//! The last two lines are left out: see the note in `register`.

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Voice of All");
    let angel = reg.interner_mut().intern("Angel");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(angel);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // GAP: "As this creature enters, choose a color. This creature has
    // protection from the chosen color." — the color is chosen as it enters.
    // `Effect::ChooseColor` can give the chosen color's protection only to
    // the creature an Aura is attached to
    // (`AttachProtectionFromChosenColor`), not to the permanent that asked.
    reg.register(CardDefinition::new(name, chars))
}
