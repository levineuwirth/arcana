// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! First-Time Flyer — `{1}{U}` 1/2 Human Pilot Ally with flying.
//! "This creature gets +1/+1 as long as there's a Lesson card in your
//! graveyard."

use std::sync::OnceLock;

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{
    CardId, ColorSet, PtValue, SmallString, StringInterner, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("First-Time Flyer");
    let human = reg.interner_mut().intern("Human");
    let pilot = reg.interner_mut().intern("Pilot");
    let ally = reg.interner_mut().intern("Ally");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(pilot);
    subtypes.0.insert(ally);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_static(vec![ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            ObjectFilter {
                custom: Some(lesson_in_its_controllers_graveyard),
                ..ObjectFilter::this_object()
            },
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        )]),
    )
}

/// The handle of "Lesson". Every interner gives the rules' subtypes the same
/// handles (`arcana_core::types::SPELL_TYPES`), so a filter function, which has
/// no registry, can name one.
fn lesson() -> SmallString {
    static LESSON: OnceLock<SmallString> = OnceLock::new();
    *LESSON.get_or_init(|| {
        StringInterner::new().lookup("Lesson").expect("Lesson is a listed spell type")
    })
}

fn lesson_in_its_controllers_graveyard(flyer: &GameObject, state: &GameState) -> bool {
    state
        .objects
        .objects_in_zone(Zone::Graveyard(flyer.controller))
        .any(|card| card.characteristics.subtypes.contains(lesson()))
}
