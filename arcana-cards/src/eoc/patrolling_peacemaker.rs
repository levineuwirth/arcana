// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Patrolling Peacemaker — `{2}{W}` 0/0 Artifact Creature — Robot Soldier
//! (white).
//! "This creature enters with two +1/+1 counters on it.
//!  Whenever an opponent commits a crime, proliferate."
//!
//! Proliferate is not a supported keyword line (it's the effect of the
//! trigger, not a printed keyword for this card) → keywords empty. The
//! "commits a crime" trigger has no matching TriggerCondition variant, so that
//! whole ability is GAP'd.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Patrolling Peacemaker");
    let robot = reg.interner_mut().intern("Robot");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(robot);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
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
        // GAP: "Whenever an opponent commits a crime, proliferate." — no
        // crime-committed TriggerCondition variant exists.
    )
}
