// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Holy Strength — `{W}` enchantment — Aura (Limited Edition Alpha).
//! "Enchant creature. Enchanted creature gets +1/+2."
//!
//! The canonical buff Aura. `with_enchant` carries the enchant target
//! requirement to the cast path; the engine attaches the Aura to that
//! target on resolution (CR 303.4f). The +1/+2 is a printed static
//! `attached_pt` continuous effect installed via `with_static` with
//! `NULL_OBJECT_ID` (repointed on entry before SBAs, zero ETB trigger),
//! following `source.attached_to` and auto-expiring when the Aura leaves.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Holy Strength");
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
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_static(vec![ContinuousEffect::attached_pt(
                NULL_OBJECT_ID,
                1,
                2,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
