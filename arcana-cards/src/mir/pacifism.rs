// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pacifism — `{1}{W}` enchantment — Aura (Mirage).
//! "Enchant creature. Enchanted creature can't attack or block."
//!
//! The canonical removal Aura. Like every Aura it declares its enchant
//! target with `with_enchant`; the engine attaches it to that creature on
//! resolution (CR 303.4f). The restriction is a pair of printed static
//! markers — `attached_cant_attack` + `attached_cant_block` — installed
//! via `with_static` with `NULL_OBJECT_ID` (zero ETB trigger), resolving
//! through `source.attached_to` and expiring when the Aura leaves.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pacifism");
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
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_static(vec![
                ContinuousEffect::attached_cant_attack(
                    NULL_OBJECT_ID,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_cant_block(
                    NULL_OBJECT_ID,
                    Duration::WhileSourceOnBattlefield,
                ),
            ]),
    )
}
