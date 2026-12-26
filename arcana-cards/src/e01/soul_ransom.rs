// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Soul Ransom — `{2}{U}{B}` enchantment — Aura.
//! "Enchant creature. You control enchanted creature. Discard two cards: This
//!  Aura's controller sacrifices it, then draws two cards. Only your opponents
//!  may activate this ability."
//!
//! "You control enchanted creature" is a static ability: control changes as
//! the Aura is attached and goes back as it leaves, with no trigger (A1.5jm).
//! GAP: the opponent-only "Discard two cards: controller sacrifices it, then
//! draws two cards" activated ability — its cost is a non-mana discard (not
//! in ActivationCost's mana+tap shape) gated to opponents only; not
//! expressible.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Soul Ransom");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}{B}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black(),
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
            )]),
    )
}
