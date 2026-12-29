// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bedrock Tortoise — `{3}{G}` 0/6 Turtle.
//! During your turn, creatures you control have hexproof.
//! Each creature you control with toughness greater than its power assigns
//! combat damage equal to its toughness rather than its power.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, PtCompare};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bedrock Tortoise");
    let turtle = reg.interner_mut().intern("Turtle");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(turtle);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(6)),
        ..Default::default()
    };

    let yours = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let tougher = yours.clone().with_pt_compare(PtCompare::ToughnessGreater);
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_keyword(NULL_OBJECT_ID, yours, KeywordAbility::Hexproof, Duration::WhileControllerTurn),
    ]).with_static(vec![
        ContinuousEffect::filtered_assigns_toughness(NULL_OBJECT_ID, tougher, Duration::WhileSourceOnBattlefield),
    ]))
}
