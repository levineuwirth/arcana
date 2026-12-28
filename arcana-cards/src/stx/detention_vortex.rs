// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Detention Vortex — `{W}` enchantment — Aura.
//! "Enchant nonland permanent. Enchanted permanent can't attack or block, and
//!  its activated abilities can't be activated. {3}: Destroy this Aura. Only
//!  your opponents may activate this ability and only as a sorcery."
//!
//! The can't-attack / can't-block restrictions are a printed static.
//! "Activated abilities can't be activated" and the opponent-only sorcery-speed
//! destroy ability have no expressible primitives — GAP those.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Detention Vortex");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted permanent can't attack or block, and its activated abilities
    // can't be activated."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "its activated abilities can't be activated" (no abilities-off
    // primitive) and "{3}: Destroy this Aura, opponents only, sorcery speed"
    // (self-destroy activated ability with opponent/timing gates).
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            // "nonland permanent" approximated by any permanent (caster's choice)
            .with_enchant(TargetFilter::Permanent(ObjectFilter::permanent())),
    )
}
