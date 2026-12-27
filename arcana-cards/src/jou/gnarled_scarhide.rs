// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gnarled Scarhide — `{B}` 2/1 Enchantment Creature — Minotaur.
//! Bestow {3}{B}.
//! This creature can't block.
//! Enchanted creature gets +2/+1 and can't block.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gnarled Scarhide");
    let minotaur = reg.interner_mut().intern("Minotaur");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(minotaur);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        // GAP: "Bestow {3}{B}" is not in the supported KeywordAbility surface
        // (Bestow casts this as an Aura; the alternate-cost/attach mechanic is
        // not expressible here).
        keywords: vec![],
        ..Default::default()
    };

    // "This creature can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    // "Enchanted creature gets +2/+1 and can't block." Both parts follow the
    // creature this is attached to, so they do nothing until Bestow is modeled.
    let bestowed = vec![
        ContinuousEffect::attached_pt(NULL_OBJECT_ID, 2, 1, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(CardDefinition::new(name, chars).with_static(cant_block).with_static(bestowed))
}
