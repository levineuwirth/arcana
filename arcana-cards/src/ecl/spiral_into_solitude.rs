// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Spiral into Solitude — `{1}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block. {1}{W},
//!  Blight 1, Sacrifice this Aura: Exile enchanted creature."
//!
//! Restriction Aura (Pacifism pattern): a printed static of
//! attached_cant_attack + attached_cant_block on the host. The self-activated
//! exile ability has non-mana costs (Blight 1, sacrifice-self — not
//! expressible in ActivationCost) and an exile-the-host effect — GAP.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Spiral into Solitude");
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
    // "Enchanted creature can't attack or block."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "{1}{W}, Blight 1, Sacrifice this Aura: Exile enchanted creature"
    // — non-mana Blight/sacrifice costs (not in ActivationCost) + exile-host.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
