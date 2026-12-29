// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Boartusk Liege — `{1}{R/G}{R/G}{R/G}` 3/4 Goblin Knight with Trample.
//! "Other red creatures you control get +1/+1."
//! "Other green creatures you control get +1/+1."
//!
//! Two abilities: a creature that is red and green gets +2/+2.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Boartusk Liege");
    let goblin = reg.interner_mut().intern("Goblin");
    let knight = reg.interner_mut().intern("Knight");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(goblin);
    subtypes.0.insert(knight);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R/G}{R/G}{R/G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    // "Other red creatures you control get +1/+1."
    let other_red = ObjectFilter::creature()
        .with_colors(ColorSet::red())
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    // "Other green creatures you control get +1/+1."
    let other_green = ObjectFilter::creature()
        .with_colors(ColorSet::green())
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_red,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_green,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
