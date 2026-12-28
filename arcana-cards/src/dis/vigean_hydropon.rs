// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vigean Hydropon — `{1}{G}{U}` 0/0 Plant Mutant.
//!
//! Graft 5 (This creature enters with five +1/+1 counters on it. Whenever
//!   another creature enters, you may move a +1/+1 counter from this creature
//!   onto it.)
//! This creature can't attack or block.
//!
//! Graft 5 is a fully-implemented parametrized keyword. The "can't attack or
//! block" self-restriction is one printed static of two parts
//! (`filtered_cant_attack` + `filtered_cant_block` over this creature).

use arcana_core::effects::{KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vigean Hydropon");
    let plant = reg.interner_mut().intern("Plant");
    let mutant = reg.interner_mut().intern("Mutant");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(plant);
    subtypes.0.insert(mutant);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(0)),
        keywords: vec![KeywordAbility::Graft(5)],
        ..Default::default()
    };

    // "This creature can't attack or block."
    let cant_attack_or_block = vec![
        ContinuousEffect::filtered_cant_attack(
            NULL_OBJECT_ID,
            ObjectFilter::this_object(),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            ObjectFilter::this_object(),
            Duration::WhileSourceOnBattlefield,
        ),
    ];
    reg.register(
        CardDefinition::new(name, chars).with_static(cant_attack_or_block),
    )
}
