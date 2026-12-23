// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Clockwork Beetle — `{1}` 0/0 Artifact Creature — Insect.
//! "This creature enters with two +1/+1 counters on it."
//! "Whenever this creature attacks or blocks, remove a +1/+1 counter from it at
//! end of combat."
//!
//! The attack-or-blocks → delayed end-of-combat removal is GAP'd: there is no
//! "attacks or blocks" trigger condition (only SelfAttacks / SelfBlocks /
//! SelfBlocksOrBecomesBlocked), and no documented way to schedule a counter
//! removal at end of combat.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Clockwork Beetle");
    let insect = reg.interner_mut().intern("Insect");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(0)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::PlusOnePlusOne,
                count: 2,
            }),
    )
    // GAP: "Whenever this creature attacks or blocks, remove a +1/+1 counter
    // from it at end of combat" — no "attacks or blocks" trigger condition and no
    // documented way to schedule the at-end-of-combat counter removal.
}
