// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sluggishness — `{1}{R}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't block. When this Aura is
//! put into a graveyard from the battlefield, return it to its owner's
//! hand."
//!
//! The can't-block restriction is a printed static. GAP: the self-recur
//! "when this Aura is put into a graveyard from the battlefield, return
//! it to hand" — a payoff that fires when the Aura itself leaves the
//! battlefield is not expressible.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sluggishness");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't block."
    let restriction = vec![ContinuousEffect::attached_cant_block(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "when put into graveyard from battlefield, return to hand" (self-leaves trigger).
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
