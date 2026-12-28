// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Archon of Absolution — `{3}{W}` 3/2 Archon with Flying.
//! Protection from white is a keyword; the attack tax is a printed static
//! [`ContinuousEffect::attack_tax`] of {1} for each attacker.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Archon of Absolution");
    let archon = reg.interner_mut().intern("Archon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(archon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![
            KeywordAbility::Flying,
            KeywordAbility::Protection(ProtectionQuality::Color(Color::White)),
        ],
        ..Default::default()
    };

    // "Creatures can't attack you or planeswalkers you control unless their
    // controller pays {1} for each of those creatures."
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::attack_tax(NULL_OBJECT_ID, 1, Duration::WhileSourceOnBattlefield),
    ]))
}
