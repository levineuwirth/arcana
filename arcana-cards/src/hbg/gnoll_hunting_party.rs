// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gnoll Hunting Party — `{5}{R}` 4/4 Creature — Gnoll.
//!
//! "As long as it's your turn, Gnoll Hunting Party has first strike."
//!
//! Left out:
//! * "This spell costs {1} less to cast for each creature you attacked
//!   with this turn." — a cast cost reduction; no primitive; GAP'd.
//! * Double team — not in the usable keyword surface; GAP'd.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gnoll Hunting Party");
    let gnoll = reg.interner_mut().intern("Gnoll");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(gnoll);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::GrantKeyword(KeywordAbility::FirstStrike),
            Duration::WhileControllerTurn,
        ),
    ]))
}
