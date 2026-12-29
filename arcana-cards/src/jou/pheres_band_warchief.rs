// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pheres-Band Warchief — `{3}{G}` 3/3 Centaur Warrior with Vigilance
//! and Trample.
//!
//! Oracle:
//! * Vigilance, trample — keyword line.
//! * Other Centaur creatures you control get +1/+1 and have vigilance
//!   and trample.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pheres-Band Warchief");
    let centaur = reg.interner_mut().intern("Centaur");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(centaur);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Vigilance, KeywordAbility::Trample],
        ..Default::default()
    };

    // "Other Centaur creatures you control get +1/+1 and have vigilance and trample."
    let other_centaurs = ObjectFilter::creature()
        .with_subtype_sym(centaur)
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            other_centaurs.clone(),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            other_centaurs.clone(),
            KeywordAbility::Vigilance,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            other_centaurs,
            KeywordAbility::Trample,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
