// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tithe Taker — `{1}{W}` 2/1 Human Soldier.
//! During your turn, spells your opponents cast cost {1} more and
//! abilities your opponents activate cost {1} more unless they're mana
//! abilities.
//! Afterlife 1.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{AbilityScope, ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tithe Taker");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(soldier);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Afterlife(1)],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::spell_cost_modifier(
            NULL_OBJECT_ID,
            ObjectFilter::default(),
            ControllerConstraint::Opponent,
            1,
            Duration::WhileControllerTurn,
        ),
        ContinuousEffect::ability_cost_modifier_for(
            NULL_OBJECT_ID,
            AbilityScope::AnyZone,
            ObjectFilter::default().controlled_by(ControllerConstraint::Opponent),
            1,
            Duration::WhileControllerTurn,
        ),
    ]))
}
