// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thraben Watcher — `{2}{W}{W}` 2/2 Angel with Flying and Vigilance.
//! Other nontoken creatures you control get +1/+1 and have vigilance.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thraben Watcher");
    let angel = reg.interner_mut().intern("Angel");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(angel);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Vigilance],
        ..Default::default()
    };

    // "Other nontoken creatures you control get +1/+1 and have vigilance."
    let other_nontokens = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .nontoken()
        .excluding_source();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            other_nontokens.clone(),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            other_nontokens,
            KeywordAbility::Vigilance,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
