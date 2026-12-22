// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Primary Unimatrix Adjunct — `{3}{W}` 2/3 Artifact Creature — Borg.
//! "Artifact creatures you control have double strike."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Primary Unimatrix Adjunct");
    let borg = reg.interner_mut().intern("Borg");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(borg);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    let artifact_creatures_you_control = ObjectFilter::new()
        .with_types(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE))
        .controlled_by(ControllerConstraint::You);

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            artifact_creatures_you_control,
            KeywordAbility::DoubleStrike,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
