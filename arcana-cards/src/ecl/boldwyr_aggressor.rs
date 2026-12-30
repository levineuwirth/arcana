// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Boldwyr Aggressor — `{3}{R}{R}` 2/5 Giant Warrior with Double strike.
//! "Other Giants you control have double strike."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Boldwyr Aggressor");
    let giant = reg.interner_mut().intern("Giant");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(giant);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![KeywordAbility::DoubleStrike],
        ..Default::default()
    };

    // "Other Giants you control have double strike."
    let other_giants = ObjectFilter::permanent()
        .with_subtype_sym(giant)
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            other_giants,
            KeywordAbility::DoubleStrike,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
