// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kirtar's Desire — `{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack. Threshold — Enchanted
//!  creature can't block as long as there are seven or more cards in your
//!  graveyard."
//!
//! The unconditional "can't attack" is a printed static
//! (`attached_cant_attack`). The Threshold "can't block as long as 7+ cards in
//! graveyard" is a conditional ("as long as") restriction with no expressible
//! graveyard-gated continuous-effect primitive, so it is GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kirtar's Desire");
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
    // "Enchanted creature can't attack."
    let cant_attack = vec![ContinuousEffect::attached_cant_attack(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: Threshold "can't block as long as 7+ cards in graveyard" —
    // conditional graveyard-gated restriction not expressible.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(cant_attack)
            .with_enchant(TargetFilter::Creature),
    )
}
