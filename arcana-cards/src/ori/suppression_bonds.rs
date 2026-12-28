// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Suppression Bonds — `{3}{W}` enchantment — Aura.
//! "Enchant nonland permanent. Enchanted permanent can't attack or block,
//!  and its activated abilities can't be activated."
//!
//! The can't-attack / can't-block restriction pair is a printed static. GAP:
//! "its activated abilities can't be activated" has no attached
//! cant-activate-abilities builder. The "nonland" enchant restriction is
//! widened to any permanent (no nonland-only enchant filter).

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Suppression Bonds");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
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
    // GAP: "its activated abilities can't be activated" — no attached builder.
    reg.register(
        // NOTE: "nonland permanent" enchant restriction widened to any permanent.
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Permanent(ObjectFilter::permanent())),
    )
}
