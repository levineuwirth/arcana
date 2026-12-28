// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Retro-Mutation — `{2}{U}` enchantment — Aura. Flash.
//! "Enchant creature. Enchanted creature is a Turtle with base power and
//! toughness 0/1. It can't attack and loses all abilities. (It also loses all
//! other creature types.)"
//!
//! One printed static of three parts: the creature types are set to Turtle
//! (`attached_set_creature_types`, so it loses its other creature types), base
//! power and toughness to 0/1 (`attached_set_pt`), and it can't attack. GAP:
//! "loses all abilities" has no attached builder.

use arcana_core::effects::{KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Retro-Mutation");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let turtle_sym = reg.interner_mut().intern("Turtle");
    let mut turtle = SubtypeSet::default();
    turtle.0.insert(turtle_sym);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };
    // "Enchanted creature is a Turtle with base power and toughness 0/1. It can't
    // attack and loses all abilities." The types are set, not added.
    let restriction = vec![
        ContinuousEffect::attached_set_creature_types(
            NULL_OBJECT_ID,
            turtle,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::attached_set_pt(NULL_OBJECT_ID, 0, 1, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "loses all abilities" has no attached builder.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
