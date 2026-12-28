// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tricks of the Trade — `{3}{U}` enchantment — Aura.
//! "Enchant creature. Enchanted creature gets +2/+0 and can't be
//!  blocked."
//!
//! The +2/+0 (`attached_pt`) and "can't be blocked" are one printed static
//! that follows the enchanted creature.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tricks of the Trade");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_static(vec![
                ContinuousEffect::attached_pt(
                    NULL_OBJECT_ID,
                    2,
                    0,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_cant_be_blocked(
                    NULL_OBJECT_ID,
                    Duration::WhileSourceOnBattlefield,
                ),
            ]),
    )
}
