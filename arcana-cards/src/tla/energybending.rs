// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Energybending — `{2}` Instant — Lesson.
//! "Lands you control gain all basic land types until end of turn.
//! Draw a card."
//!
//! The lands affected are those you control as this resolves (CR 611.2c). Each
//! keeps its other types and abilities and gains the mana ability of every
//! basic land type (CR 305.6, 305.7), which the engine derives from the
//! computed subtypes.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

const BASIC_LAND_TYPES: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Energybending");
    let lesson = reg.interner_mut().intern("Lesson");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lesson);
    for land_type in BASIC_LAND_TYPES {
        reg.interner_mut().intern(land_type);
    }
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine::INSTANT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Lands you control gain all basic land types until end of turn. Draw a card."
                .into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let mut basics = SubtypeSet::default();
    for land_type in BASIC_LAND_TYPES {
        basics.0.insert(
            reg.interner().lookup(land_type).expect("basic land types interned during register()"),
        );
    }
    let your_lands = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let mut effects: Vec<Effect> = script::ids_matching(state, &your_lands, entry.controller)
        .into_iter()
        .map(|land| Effect::InstallContinuousEffect {
            effect: ContinuousEffect::add_subtypes(
                entry.source,
                land,
                basics.clone(),
                Duration::EndOfTurn,
            ),
        })
        .collect();
    effects.push(Effect::DrawCards { player: entry.controller, count: 1 });
    effects
}
