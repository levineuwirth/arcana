// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Scorpion Sentinel — `{1}{U}` 1/4 Artifact Creature — Robot Scorpion.
//! As long as you control seven or more lands, this creature gets +3/+0.

use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Scorpion Sentinel");
    let robot = reg.interner_mut().intern("Robot");
    let scorpion = reg.interner_mut().intern("Scorpion");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(robot);
    subtypes.0.insert(scorpion);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::ControllerControlsAtLeast {
                filter: ObjectFilter::permanent().with_types(TypeLine::LAND.into()),
                min: 7,
            },
            SelfModification::ModifyPt {
                power: 3,
                toughness: 0,
            },
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
