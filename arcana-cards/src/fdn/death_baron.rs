// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Death Baron — `{1}{B}{B}` 2/2 Creature — Zombie Wizard.
//! Skeletons you control and other Zombies you control get +1/+1 and have deathtouch.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Death Baron");
    let zombie = reg.interner_mut().intern("Zombie");
    let wizard = reg.interner_mut().intern("Wizard");
    let skeleton = reg.interner_mut().intern("Skeleton");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    let lord_filter = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .with_subtypes_any(vec![skeleton, zombie])
        .excluding_source();

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            lord_filter.clone(),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            lord_filter,
            KeywordAbility::Deathtouch,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
