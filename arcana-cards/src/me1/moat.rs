// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Moat — `{2}{W}{W}` enchantment. "Creatures without flying can't
//! attack."
//!
//! Implementation: a printed static, a filtered can't-attack restriction over
//! creatures WITHOUT flying (layer-aware keyword exclusion).

use arcana_core::effects::{KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Moat");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    // "Creatures without flying can't attack."
    let restriction = vec![ContinuousEffect::filtered_cant_attack(
        NULL_OBJECT_ID,
        ObjectFilter::creature().without_keyword(KeywordAbility::Flying),
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(restriction),
    )
}
