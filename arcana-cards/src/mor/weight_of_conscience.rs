// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Weight of Conscience — `{1}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack. Tap two untapped
//!  creatures you control that share a creature type: Exile enchanted
//!  creature."
//!
//! Restriction Aura. The "can't attack" clause is a printed static
//! (`attached_cant_attack`). The activated ability whose cost is "tap two
//! untapped creatures you control that share a creature type" has no
//! expressible ActivationCost shape (tap-other-creatures with a shared-type
//! constraint is not modeled) and is GAPped.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Weight of Conscience");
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
    // GAP: "Tap two untapped creatures that share a creature type: exile
    // enchanted creature" — tap-other-creatures shared-type cost not modeled.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(cant_attack)
            .with_enchant(TargetFilter::Creature),
    )
}
