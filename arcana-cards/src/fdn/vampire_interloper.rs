// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vampire Interloper — `{1}{B}` 2/1 Vampire Scout.
//! Flying.
//! This creature can't block. (GAP — a pure continuous self-static with
//! no trigger or cost; there is no static-can't-block primitive in this
//! card class. ForbidBlocking is a one-shot targeted effect, not a
//! self-static.)

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vampire Interloper");
    let vampire = reg.interner_mut().intern("Vampire");
    let scout = reg.interner_mut().intern("Scout");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vampire);
    subtypes.0.insert(scout);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // GAP: static "This creature can't block." — no self-static can't-block
    // primitive (ForbidBlocking is a one-shot targeted effect, not a static).
    reg.register(CardDefinition::new(name, chars))
}
