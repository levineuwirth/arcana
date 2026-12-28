// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vedalken Infiltrator — `{1}{U}` 1/3 Vedalken Rogue.
//! This creature can't be blocked.
//! Metalcraft — This creature gets +1/+0 as long as you control three or more
//! artifacts. (GAP: conditional static continuous buff not expressible.)

use arcana_core::layers::{Duration, ContinuousEffect, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vedalken Infiltrator");
    let vedalken = reg.interner_mut().intern("Vedalken");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vedalken);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    // GAP: Metalcraft — "gets +1/+0 as long as you control three or more
    // artifacts" — conditional static continuous buff not expressible.

    // "This creature can't be blocked."
    let unblockable = vec![ContinuousEffect::conditional_self(
        NULL_OBJECT_ID,
        SourceCondition::Always,
        SelfModification::CantBeBlocked,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(unblockable),
    )
}
