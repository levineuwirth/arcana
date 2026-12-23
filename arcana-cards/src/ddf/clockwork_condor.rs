// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Clockwork Condor — `{4}` 0/0 Artifact Creature — Bird.
//!
//! * Flying.
//! * This creature enters with three +1/+1 counters on it.
//! * Whenever this creature attacks or blocks, remove a +1/+1 counter from it
//!   at end of combat. — GAP'd: there is no end-of-combat delayed timing nor
//!   a delayed "remove counter" action, so the deferred counter removal is
//!   not expressible.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Clockwork Condor");
    let bird = reg.interner_mut().intern("Bird");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(0)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::PlusOnePlusOne,
                count: 3,
            }),
    )
}

// GAP: "Whenever this creature attacks or blocks, remove a +1/+1 counter
// from it at end of combat." No end-of-combat delayed timing and no delayed
// RemoveCounters action are available; removing the counter immediately
// would wrongly change its P/T during combat damage.
