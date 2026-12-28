// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Lost in Thought — `{1}{U}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block, and its
//!  activated abilities can't be activated. Its controller may exile three
//!  cards from their graveyard for that player to ignore this effect until
//!  end of turn."
//!
//! Restriction Aura (Pacifism pattern). The can't-attack / can't-block markers
//! are a printed static. The "activated abilities can't be activated" clause
//! has no `attached_*` builder, and the graveyard opt-out is not expressible —
//! both noted as GAPs.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Lost in Thought");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't attack or block, and its activated abilities
    // can't be activated."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "its activated abilities can't be activated" — no attached_* builder.
    // GAP: "may exile three cards from graveyard to ignore this effect" opt-out.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
