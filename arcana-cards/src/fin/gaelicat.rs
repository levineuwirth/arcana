// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gaelicat — `{2}{W}` 1/3 Creature — Cat.
//! "Flying, vigilance.
//! As long as you control two or more artifacts, this creature gets +2/+0."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gaelicat");
    let cat = reg.interner_mut().intern("Cat");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(cat);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Vigilance],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::ControllerControlsAtLeast {
                filter: ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
                min: 2,
            },
            SelfModification::ModifyPt {
                power: 2,
                toughness: 0,
            },
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
