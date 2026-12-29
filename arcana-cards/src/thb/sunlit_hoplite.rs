// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sunlit Hoplite — `{1}{W}` 2/1 Human Soldier.
//!
//! "During your turn, this creature has first strike."
//! "This creature gets +1/+0 as long as you control an Elspeth planeswalker."
//! is left out (GAP).

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sunlit Hoplite");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    // GAP: "This creature gets +1/+0 as long as you control an Elspeth planeswalker." — conditional static.
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::GrantKeyword(KeywordAbility::FirstStrike),
            Duration::WhileControllerTurn,
        ),
    ]))
}
