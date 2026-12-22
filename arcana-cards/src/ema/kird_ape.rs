// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kird Ape — `{R}` 1/1 Ape. "This creature gets +1/+2 as long as you control
//! a Forest."

use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kird Ape");
    let ape = reg.interner_mut().intern("Ape");
    let forest = reg.interner_mut().intern("Forest");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(ape);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_static(vec![ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::ControllerControlsAtLeast {
                filter: ObjectFilter::new()
                    .with_types(TypeLine::LAND.into())
                    .with_subtype_sym(forest),
                min: 1,
            },
            SelfModification::ModifyPt {
                power: 1,
                toughness: 2,
            },
            Duration::WhileSourceOnBattlefield,
        )]),
    )
}
