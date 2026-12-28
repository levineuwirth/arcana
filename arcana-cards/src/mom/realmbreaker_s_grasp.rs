// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Realmbreaker's Grasp — `{1}{W}` enchantment — Aura (March of the Machine).
//! "Enchant artifact or creature. Enchanted permanent can't attack or
//!  block, and its activated abilities can't be activated unless they're
//!  mana abilities."
//!
//! The can't-attack / can't-block restriction is the Pacifism pair, a printed
//! static. The activated-ability lockdown ("can't be activated unless mana
//! abilities") has no `attached_*` builder and is GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Realmbreaker's Grasp");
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
    // "Enchanted permanent can't attack or block, and its activated abilities
    // can't be activated unless they're mana abilities."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "activated abilities can't be activated unless they're mana
    // abilities" — no attached_* builder for ability lockdown.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            // NOTE: artifact-or-creature widened to any permanent
            .with_enchant(TargetFilter::Permanent(ObjectFilter::permanent())),
    )
}
