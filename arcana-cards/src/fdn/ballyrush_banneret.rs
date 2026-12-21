// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ballyrush Banneret — `{1}{W}` 2/1 Creature — Kithkin Soldier.
//! Kithkin spells and Soldier spells you cast cost {1} less to cast.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ballyrush Banneret");
    let kithkin = reg.interner_mut().intern("Kithkin");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(kithkin);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    let spell_filter = ObjectFilter::new().with_subtypes_any(vec![kithkin, soldier]);

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::spell_cost_modifier(
            NULL_OBJECT_ID,
            spell_filter,
            ControllerConstraint::You,
            -1,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
