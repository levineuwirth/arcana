// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Navigation Orb — {3} artifact (March of the Machine Commander,
//! 2023). "{2}, {T}, Sacrifice this artifact: Search your library for
//! up to two basic land cards and/or Gate cards, reveal those cards,
//! put one onto the battlefield tapped and the other into your hand,
//! then shuffle."

use arcana_core::effects::{Effect, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{listed_subtype, CardId, ColorSet, SmallString, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Navigation Orb");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(
            ActivatedAbilityDef {
                text: "{2}, {T}, Sacrifice this artifact: Search your \
                       library for up to two basic land cards and/or Gate \
                       cards, reveal those cards, put one onto the \
                       battlefield tapped and the other into your hand, \
                       then shuffle."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}").expect("valid cost"),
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
                effect: fetch_lands,
            },
        ),
    )
}

const GATE: SmallString = listed_subtype("Gate");

fn is_basic_land_or_gate(obj: &GameObject, _state: &GameState) -> bool {
    let chars = &obj.characteristics;
    (chars.types.is_land() && chars.supertypes.is_basic()) || chars.subtypes.contains(GATE)
}

fn fetch_lands(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter {
        custom: Some(is_basic_land_or_gate),
        ..ObjectFilter::default()
    };
    vec![Effect::SearchLibrary {
        player: ctx.controller,
        find: vec![SearchFor {
            filter,
            to: vec![SearchTo::Battlefield { tapped: true }, SearchTo::Hand { reveal: true }],
        }],
        different_names: false,
    }]
}
