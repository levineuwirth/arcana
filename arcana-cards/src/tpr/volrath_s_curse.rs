// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Volrath's Curse — `{1}{U}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block, and its
//! activated abilities can't be activated. That creature's controller may
//! sacrifice a permanent of their choice for that player to ignore this
//! effect until end of turn. {1}{U}: Return this Aura to its owner's hand."
//!
//! The can't-attack / can't-block restriction is a printed static of the two
//! attached markers. The "activated abilities can't be activated", the
//! sacrifice-to-ignore clause, and the activated bounce ability have no
//! expressible builders — GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Volrath's Curse");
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
    // GAP: "activated abilities can't be activated", the sacrifice-to-ignore
    // clause, and the "{1}{U}: Return this Aura to its owner's hand" ability.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
