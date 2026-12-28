// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Seatower Imprisonment — `{2}{W}{W}` enchantment — Aura.
//! "Enchant creature or planeswalker you don't control.
//!  When this enchantment enters, conjure a card named Soldiers of the
//!  Watch onto the battlefield.
//!  Enchanted permanent can't attack or block, and its activated
//!  abilities can't be activated."
//!
//! The restriction is the Pacifism pair (attached_cant_attack +
//! attached_cant_block). Enchant "creature or planeswalker" has no
//! disjunction filter — widened to any permanent. The ETB conjure and
//! the "activated abilities can't be activated" clause are GAPs.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Seatower Imprisonment");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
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
    // GAP: conjure a card named Soldiers of the Watch (Conjure unsupported)
    // GAP: "its activated abilities can't be activated" (no attached marker)
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            // NOTE: creature-or-planeswalker widened to any permanent
            .with_enchant(TargetFilter::Permanent(ObjectFilter::permanent())),
    )
}
