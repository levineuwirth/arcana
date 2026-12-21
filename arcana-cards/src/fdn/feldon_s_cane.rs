// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Feldon's Cane — `{1}` artifact (Foundations).
//! "{T}, Exile this artifact: Shuffle your graveyard into your library."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Feldon's Cane");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{T}, Exile this artifact: Shuffle your graveyard into your library.".into(),
            cost: ActivationCost {
                tap: true,
                exile_self: true,
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: shuffle_graveyard_into_library,
        }),
    )
}

fn shuffle_graveyard_into_library(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let gy = script::graveyard_ids_matching(
        state,
        &ObjectFilter::default(),
        ctx.controller,
        ctx.controller,
    );
    let mut out = Vec::new();
    if !gy.is_empty() {
        out.push(Effect::ForEach {
            targets: gy,
            effect: Box::new(Effect::PutOnBottomOfLibrary {
                target: NULL_OBJECT_ID,
            }),
        });
    }
    out.push(Effect::Shuffle { player: ctx.controller });
    out
}
