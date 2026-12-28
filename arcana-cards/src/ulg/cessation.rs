// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cessation — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack. When this Aura is
//!  put into a graveyard from the battlefield, return it to its owner's
//!  hand."
//!
//! The can't-attack restriction is a printed static (`attached_cant_attack`).
//! The self-bounce-on-leave payoff is a GAP — payoffs that fire when the Aura
//! itself leaves the battlefield are not expressible here.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cessation");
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
    // "Enchanted creature can't attack."
    let cant_attack = vec![ContinuousEffect::attached_cant_attack(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        // GAP: "when this Aura is put into a graveyard, return it to hand"
        // — payoff keyed on the Aura itself leaving is not expressible.
        CardDefinition::new(name, chars)
            .with_static(cant_attack)
            .with_enchant(TargetFilter::Creature),
    )
}
