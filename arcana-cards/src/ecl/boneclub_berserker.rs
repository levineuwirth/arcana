// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Boneclub Berserker — `{3}{R}` 2/4 red Goblin Berserker.
//! "This creature gets +2/+0 for each other Goblin you control."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Boneclub Berserker");
    let goblin = reg.interner_mut().intern("Goblin");
    let berserker = reg.interner_mut().intern("Berserker");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(goblin);
    subtypes.0.insert(berserker);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    // "Goblin", not "Goblin creature": a noncreature Goblin permanent
    // (Kindred) counts, so the count filter names no card type.
    reg.register(
        CardDefinition::new(name, chars).with_static(vec![
            ContinuousEffect::filtered_pump_per_match(
                NULL_OBJECT_ID,
                ObjectFilter::this_object(),
                ObjectFilter::permanent()
                    .with_subtype_sym(goblin)
                    .controlled_by(ControllerConstraint::You)
                    .excluding_source(),
                2,
                0,
                Duration::WhileSourceOnBattlefield,
            ),
        ]),
    )
}
