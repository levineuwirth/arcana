// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Etched Champion — `{3}` 2/2 Artifact Creature — Soldier (Modern Masters 2015).
//! "Metalcraft — This creature has protection from each color as long as you
//! control three or more artifacts."

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Etched Champion");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::ControllerControlsAtLeast {
                filter: ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
                min: 3,
            },
            SelfModification::GrantKeyword(KeywordAbility::Protection(
                ProtectionQuality::AnyColor,
            )),
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
