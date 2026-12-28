// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Demotion — `{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't block, and its activated
//!  abilities can't be activated."
//!
//! The "can't block" restriction is a printed static (`attached_cant_block`).
//! The "activated abilities can't be activated" clause has no attached grant
//! here, so it is GAP'd; the can't-block lock is faithful.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Demotion");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't block, and its activated abilities can't be
    // activated."
    let restriction = vec![ContinuousEffect::attached_cant_block(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "its activated abilities can't be activated" has no attached grant
    // here; the can't-block restriction is written.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
