// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Choking Restraints — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block. {3}{W}{W},
//!  Sacrifice this Aura: Exile enchanted creature."
//!
//! The can't-attack / can't-block restriction is the Pacifism pair of
//! `attached_cant_*` parts, a printed static. The "{3}{W}{W}, Sacrifice this
//! Aura: exile enchanted creature" is the Aura's OWN activated ability with a
//! sacrifice cost (not a host grant; sacrifice-as-cost is not an expressible
//! ActivationCost in the demonstrated API), so it is GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Choking Restraints");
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
    // GAP: "{3}{W}{W}, Sacrifice this Aura: exile enchanted creature" — the
    // Aura's own sacrifice-cost activated ability.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
