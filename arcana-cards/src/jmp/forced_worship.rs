// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Forced Worship — `{1}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack.
//!  {2}{W}: Return this Aura to its owner's hand."
//!
//! The can't-attack restriction is a printed static (`attached_cant_attack`).
//! The "{2}{W}: Return this Aura to its owner's hand" is an activated
//! ability of the Aura itself (not a host grant); the attached_* builder
//! surface covers host grants only, so that bounce ability is gapped.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Forced Worship");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't attack."
    let cant_attack = vec![ContinuousEffect::attached_cant_attack(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "{2}{W}: Return this Aura to its owner's hand" — the Aura's own
    // activated ability is not expressible via the attached_* host-grant API.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(cant_attack)
            .with_enchant(TargetFilter::Creature),
    )
}
