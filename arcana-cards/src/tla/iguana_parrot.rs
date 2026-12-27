// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Iguana Parrot — `{2}{U}` 2/2 Creature — Lizard Bird Pirate.
//! Flying, vigilance.
//! Prowess (Whenever you cast a noncreature spell, this creature gets +1/+1
//!   until end of turn.)
//!
//! Keyword line: Flying, Vigilance, Prowess. The engine puts the prowess
//! trigger on the stack (CR 702.108a).

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Iguana Parrot");
    let lizard = reg.interner_mut().intern("Lizard");
    let bird = reg.interner_mut().intern("Bird");
    let pirate = reg.interner_mut().intern("Pirate");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lizard);
    subtypes.0.insert(bird);
    subtypes.0.insert(pirate);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Vigilance, KeywordAbility::Prowess],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars))
}

