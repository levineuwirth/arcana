// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Archetype of Finality — `{4}{B}{B}` 2/3 Enchantment Creature —
//! Gorgon.
//!
//! Oracle:
//! * Creatures you control have deathtouch.
//! * Creatures your opponents control lose deathtouch and can't have or gain
//!   deathtouch.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Archetype of Finality");
    let gorgon = reg.interner_mut().intern("Gorgon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(gorgon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![],
        ..Default::default()
    };

    // GAP: "can't have or gain deathtouch". An effect that starts later still gives it
    // to them; the engine has no way to forbid a keyword.

    // "Creatures you control have deathtouch."
    let yours = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    // "Creatures your opponents control lose deathtouch."
    let theirs = ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                yours,
                KeywordAbility::Deathtouch,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![ContinuousEffect::filtered_remove_keyword(
                NULL_OBJECT_ID,
                theirs,
                KeywordAbility::Deathtouch,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
