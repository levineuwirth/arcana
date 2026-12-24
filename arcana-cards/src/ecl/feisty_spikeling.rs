// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Feisty Spikeling — `{1}{R/W}` 2/1 Shapeshifter.
//!
//! Oracle:
//! * Changeling (This card is every creature type.)
//! * During your turn, this creature has first strike.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Feisty Spikeling");
    let shapeshifter = reg.interner_mut().intern("Shapeshifter");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shapeshifter);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R/W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Changeling],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_static(vec![
            // `WhileControllerTurn` is live only while this creature's
            // controller is the active player.
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::Always,
                SelfModification::GrantKeyword(KeywordAbility::FirstStrike),
                Duration::WhileControllerTurn,
            ),
        ]),
    )
}
