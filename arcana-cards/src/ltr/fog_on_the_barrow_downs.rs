// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fog on the Barrow-Downs — `{2}{W}` enchantment — Aura.
//! "Enchant creature
//!  Enchanted creature is a Spirit and can't attack or block. (It loses all
//!  other creature types.)"
//!
//! Sets the host's creature types to Spirit (`attached_set_creature_types`, so
//! it loses its other creature types) plus the standard can't-attack and
//! can't-block markers: one printed static of three parts.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fog on the Barrow-Downs");
    let aura = reg.interner_mut().intern("Aura");
    let spirit_sym = reg.interner_mut().intern("Spirit");
    // "Loses all other creature types": the creature types are set, not added.
    let mut spirit = SubtypeSet::default();
    spirit.0.insert(spirit_sym);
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
    // "Enchanted creature is a Spirit and can't attack or block. (It loses all other
    // creature types.)"
    let restriction = vec![
        ContinuousEffect::attached_set_creature_types(
            NULL_OBJECT_ID,
            spirit,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
