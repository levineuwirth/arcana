// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Aether Figment — `{1}{U}` 1/1 Creature — Illusion.
//! Kicker {3} — not in the usable keyword surface; GAP'd.
//! "If this creature was kicked, it enters with two +1/+1 counters on it." —
//! depends on the cast-time kicked flag (no demonstrated accessor); GAP'd.
//! "This creature can't be blocked." — a printed static.

use arcana_core::layers::{Duration, ContinuousEffect, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Aether Figment");
    let illusion = reg.interner_mut().intern("Illusion");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(illusion);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        // GAP: Kicker {3} — not in the usable keyword surface.
        ..Default::default()
    };

    // "This creature can't be blocked."
    let unblockable = vec![ContinuousEffect::conditional_self(
        NULL_OBJECT_ID,
        SourceCondition::Always,
        SelfModification::CantBeBlocked,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "If this creature was kicked, it enters with two +1/+1 counters on
    // it." — the kicked cast-time flag has no demonstrated trigger accessor.
    reg.register(
        CardDefinition::new(name, chars).with_static(unblockable),
    )
}
