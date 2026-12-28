// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Visions of Brutality — `{1}{B}` enchantment — Aura (Devoid, colorless).
//! "Devoid. Enchant creature. Enchanted creature can't block. Whenever
//!  enchanted creature deals damage, its controller loses that much life."
//!
//! Devoid makes the card colorless. "Can't block" is a printed static
//! (`attached_cant_block`). The "whenever enchanted creature deals damage, its
//! controller loses that much life" payoff keys on dealing damage, which is
//! not a wrappable Self* condition — GAP.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Visions of Brutality");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't block."
    let restriction = vec![ContinuousEffect::attached_cant_block(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "whenever enchanted creature deals damage, its controller loses
    // that much life" — "deals damage" is not a wrappable Self* condition.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
