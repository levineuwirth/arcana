// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bearer of Silence — `{1}{B}` 2/1 Eldrazi with Flying.
//!
//! Devoid (the card is colorless).
//! "When you cast this spell, you may pay {1}{C}. If you do, target opponent
//!  sacrifices a creature." — a cast trigger with an optional payment; there is
//!  no matching trigger condition for "when you cast this spell" (GAP).
//! Flying — wired as a base keyword.
//! "This creature can't block." — a printed static.

use arcana_core::effects::{KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bearer of Silence");
    let eldrazi = reg.interner_mut().intern("Eldrazi");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(eldrazi);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // "This creature can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "When you cast this spell, you may pay {1}{C}. If you do, target
    //      opponent sacrifices a creature." — a cast trigger with an optional
    //      payment; no matching trigger condition for "when you cast this spell".
    reg.register(
        CardDefinition::new(name, chars).with_static(cant_block),
    )
}
