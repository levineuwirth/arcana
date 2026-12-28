// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Protective Bubble — `{3}{U}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't be blocked and has shroud."
//!
//! Evasion + protection Aura. One printed static of two parts:
//! `attached_cant_be_blocked` and an `attached_keyword(Shroud)`.

use arcana_core::effects::{KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Protective Bubble");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't be blocked and has shroud."
    let restriction = vec![
        ContinuousEffect::attached_cant_be_blocked(
            NULL_OBJECT_ID,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::attached_keyword(
            NULL_OBJECT_ID,
            KeywordAbility::Shroud,
            Duration::WhileSourceOnBattlefield,
        ),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
