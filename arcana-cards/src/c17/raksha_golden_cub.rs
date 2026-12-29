// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Raksha Golden Cub — `{5}{W}{W}` 3/4 Legendary Cat Soldier with Vigilance.
//!
//! Oracle text:
//! * Vigilance — base keyword.
//! * "As long as Raksha Golden Cub is equipped, Cat creatures you control
//!   get +2/+2 and have double strike."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Raksha Golden Cub");
    let cat = reg.interner_mut().intern("Cat");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(cat);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Vigilance],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_subtypes_any(vec![cat]).controlled_by(ControllerConstraint::You),
            2, 2,
            Duration::WhileSourceEquipped,
        ),
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_subtypes_any(vec![cat]).controlled_by(ControllerConstraint::You),
            KeywordAbility::DoubleStrike,
            Duration::WhileSourceEquipped,
        ),
    ]))
}
