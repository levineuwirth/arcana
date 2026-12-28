// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Unchained Berserker — `{1}{R}` 1/1 Human Berserker.
//! "Protection from white. This creature gets +2/+0 as long as it's
//! attacking."
//!
//! Protection from white is a keyword; the +2/+0 is a printed static with
//! `SourceCondition::Attacking`.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Unchained Berserker");
    let human = reg.interner_mut().intern("Human");
    let berserker = reg.interner_mut().intern("Berserker");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(berserker);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Protection(ProtectionQuality::Color(Color::White))],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Attacking,
            SelfModification::ModifyPt { power: 2, toughness: 0 },
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
