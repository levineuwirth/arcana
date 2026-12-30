// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rageblood Shaman — `{1}{R}{R}` 2/3 Minotaur Shaman with Trample.
//!
//! Oracle:
//! * Trample (keyword line).
//! * Other Minotaur creatures you control get +1/+1 and have trample.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rageblood Shaman");
    let minotaur = reg.interner_mut().intern("Minotaur");
    let shaman = reg.interner_mut().intern("Shaman");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(minotaur);
    subtypes.0.insert(shaman);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    // "Other Minotaur creatures you control get +1/+1 and have trample."
    let other_minotaurs = ObjectFilter::creature()
        .with_subtype_sym(minotaur)
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            other_minotaurs.clone(),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            other_minotaurs,
            KeywordAbility::Trample,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
