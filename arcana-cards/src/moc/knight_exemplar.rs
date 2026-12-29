// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Knight Exemplar — `{1}{W}{W}` 2/2 Human Knight.
//! First strike.
//! Other Knight creatures you control get +1/+1 and have indestructible.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Knight Exemplar");
    let human = reg.interner_mut().intern("Human");
    let knight = reg.interner_mut().intern("Knight");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(knight);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::FirstStrike],
        ..Default::default()
    };

    // "Other Knight creatures you control get +1/+1 and have indestructible."
    let other_knights = ObjectFilter::creature()
        .with_subtype_sym(knight)
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            other_knights.clone(),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            other_knights,
            KeywordAbility::Indestructible,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
