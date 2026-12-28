// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cage of Hands — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block. {1}{W}: Return
//!  this Aura to its owner's hand."
//!
//! The restriction is the Pacifism pair — `attached_cant_attack` +
//! `attached_cant_block`, a printed static. The Aura's own "{1}{W}: Return
//! this Aura to its owner's hand" activated ability is not part of the
//! demonstrated Aura surface here, so it is GAP'd; the lockdown is faithful.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cage of Hands");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't attack or block."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "{1}{W}: Return this Aura to its owner's hand" (an ability on the
    // Aura itself) is not part of the demonstrated Aura surface here; the
    // can't-attack/can't-block restriction is written.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
