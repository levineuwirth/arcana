// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Moonsilver Key — `{2}` artifact.
//! "{1}, {T}, Sacrifice this artifact: Search your library for an artifact
//! card with a mana ability or a basic land card, reveal it, put it into
//! your hand, then shuffle." Modeled as a tutor-to-hand over artifact or
//! basic land cards; the "with a mana ability" refinement is not
//! expressible (see GAP below).

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Moonsilver Key");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(
            ActivatedAbilityDef {
                text: "{1}, {T}, Sacrifice this artifact: Search your \
                       library for an artifact card with a mana ability or \
                       a basic land card, reveal it, put it into your hand, \
                       then shuffle."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}").expect("valid cost"),
                    tap: true,
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: tutor_rock_or_land,
            },
        ),
    )
}

fn is_artifact_or_basic_land(obj: &GameObject, _state: &GameState) -> bool {
    obj.is_artifact() || (obj.is_land() && obj.characteristics.supertypes.is_basic())
}

fn tutor_rock_or_land(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "an artifact card with a mana ability" — "with a mana ability"
    // is not expressible in ObjectFilter; this tutors any artifact or
    // basic land card.
    vec![Effect::TutorToHand {
        player: ctx.controller,
        filter: ObjectFilter {
            custom: Some(is_artifact_or_basic_land),
            ..ObjectFilter::default()
        },
        reveal: true,
    }]
}
