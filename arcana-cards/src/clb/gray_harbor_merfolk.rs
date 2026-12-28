// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gray Harbor Merfolk — `{1}{U}` 0/3 Merfolk Rogue.
//!
//! This creature can't be blocked.
//! This creature gets +2/+0 as long as you control a commander that's
//!   a creature or planeswalker.
//!
//! "This creature can't be blocked" is a printed static. The conditional +2/+0
//! line is gated on controlling a commander that's a creature or planeswalker
//! — a turn-independent but commander-zone-aware conditional pump with no
//! expressible constructor — so it stays GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gray Harbor Merfolk");
    let merfolk = reg.interner_mut().intern("Merfolk");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(merfolk);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    // "This creature can't be blocked."
    let unblockable = vec![ContinuousEffect::conditional_self(
        NULL_OBJECT_ID,
        SourceCondition::Always,
        SelfModification::CantBeBlocked,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: static "+2/+0 as long as you control a commander that's a
    // creature or planeswalker." — commander-zone-conditional pump,
    // no expressible conditional-static constructor.
    reg.register(
        CardDefinition::new(name, chars).with_static(unblockable),
    )
}
