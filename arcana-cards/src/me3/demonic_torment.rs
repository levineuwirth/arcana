// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Demonic Torment — `{2}{B}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack. Prevent all combat
//!  damage that would be dealt by enchanted creature."
//!
//! The can't-attack restriction is a printed static. The "prevent all combat
//! damage dealt by enchanted creature" clause is a damage-prevention
//! replacement on the host with no attached_* builder — GAP.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Demonic Torment");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't attack."
    let cant_attack = vec![ContinuousEffect::attached_cant_attack(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "prevent all combat damage dealt by enchanted creature" — no
    // attached_* damage-prevention builder.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(cant_attack)
            .with_enchant(TargetFilter::Creature),
    )
}
