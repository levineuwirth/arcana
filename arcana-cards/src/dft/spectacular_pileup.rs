// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Spectacular Pileup — `{3}{W}{W}` sorcery.
//! "All creatures and Vehicles lose indestructible until end of turn, then
//! destroy all creatures and Vehicles."
//! "Cycling {2}"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Spectacular Pileup");
    let _vehicle = reg.interner_mut().intern("Vehicle");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Cycling(
            ManaCost::parse("{2}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "All creatures and Vehicles lose indestructible until end of turn, then destroy all creatures and Vehicles.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let mut ids: Vec<ObjectId> =
        script::ids_matching(state, &ObjectFilter::creature(), entry.controller);
    if let Some(vehicle) = reg.interner().lookup("Vehicle") {
        let vehicle_filter = ObjectFilter::permanent()
            .with_types(TypeLine::ARTIFACT.into())
            .with_subtype_sym(vehicle);
        for id in script::ids_matching(state, &vehicle_filter, entry.controller) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        return Vec::new();
    }
    let mut effects: Vec<Effect> = ids
        .iter()
        .map(|&id| Effect::InstallContinuousEffect {
            effect: ContinuousEffect::remove_keyword(
                entry.source,
                id,
                KeywordAbility::Indestructible,
                Duration::EndOfTurn,
            ),
        })
        .collect();
    effects.push(Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::DestroyPermanent {
            target: NULL_OBJECT_ID,
        }),
    });
    effects
}
