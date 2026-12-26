// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Become the Pilot — `{3}{U}{U}` enchantment — Aura.
//! "Enchant noncommander creature. You control enchanted creature. Enchanted
//!  creature gets +2/+2 and can't be blocked unless it's attacking its owner or a
//!  permanent its owner controls."
//!
//! "You control enchanted creature" is a static ability: control changes as
//! the Aura is attached and goes back as it leaves, with no trigger (A1.5jm).
//! So is the +2/+2.
//! GAP: the conditional "can't be blocked unless it's attacking its owner or
//! a permanent its owner controls" is not expressible.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Become the Pilot");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    // NOTE: "noncommander" restriction approximated by caster's choice of Creature target.
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_static(vec![ContinuousEffect::attached_control(
                NULL_OBJECT_ID,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![ContinuousEffect::attached_pt(
                NULL_OBJECT_ID,
                2,
                2,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
