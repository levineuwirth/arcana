// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Trapped in the Tower — `{1}{W}` enchantment — Aura.
//! "Enchant creature without flying. Enchanted creature can't attack or block,
//!  and its activated abilities can't be activated."
//!
//! Restriction Aura. can't-attack + can't-block are one printed static (the
//! Pacifism pattern). The "activated abilities can't be activated" clause has
//! no attached_* builder — GAP. The "without flying" enchant restriction is
//! approximated by TargetFilter::Creature (no keyword-excluding enchant
//! filter).

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Trapped in the Tower");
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
    // "Enchanted creature can't attack or block, and its activated abilities
    // can't be activated."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "its activated abilities can't be activated" — no attached_* builder.
    // NOTE: "without flying" enchant restriction approximated by TargetFilter::Creature
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
