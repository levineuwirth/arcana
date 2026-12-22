// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Blade Instructor — `{2}{W}` 3/1 Human Soldier with Mentor.
//! Guilds of Ravnica common; a three-mana white creature that places
//! +1/+1 counters on weaker attackers via Mentor.
//!
//! # Rules references
//!
//! * CR 702.134 — Mentor. Whenever this creature attacks, put a +1/+1
//!   counter on target attacking creature with lesser power. Engine
//!   wiring lives in the combat attack trigger pipeline.
//!
//! Mentor is a fully-implemented keyword; listing it in `keywords`
//! is sufficient — the runtime pipeline handles the trigger.

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Blade Instructor");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Mentor],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
