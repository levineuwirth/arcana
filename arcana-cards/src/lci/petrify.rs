// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Petrify — `{1}{W}` enchantment — Aura.
//! "Enchant artifact or creature. Enchanted permanent can't attack or
//! block, and its activated abilities can't be activated."
//!
//! Enchant artifact-or-creature has no disjunction filter, so the enchant
//! target is widened to any permanent. The can't-attack and can't-block
//! restrictions are a printed static. The "activated abilities can't be
//! activated" clause has no attached_* builder and is a GAP.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Petrify");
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
    // can't be activated."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "its activated abilities can't be activated" — no attached_* builder.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            // NOTE: artifact-or-creature widened to any permanent.
            .with_enchant(TargetFilter::Permanent(ObjectFilter::permanent())),
    )
}
