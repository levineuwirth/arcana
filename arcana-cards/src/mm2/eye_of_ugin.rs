// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Eye of Ugin — legendary nonbasic land (Worldwake, 2010).
//! "Colorless Eldrazi spells you cast cost {2} less to cast."
//! "{7}, {T}: Search your library for a colorless creature card, reveal it,
//! put it into your hand, then shuffle."

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

fn all_colors() -> ColorSet {
    ColorSet::white()
        | ColorSet::blue()
        | ColorSet::black()
        | ColorSet::red()
        | ColorSet::green()
}

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Eye of Ugin");
    let eldrazi = reg.interner_mut().intern("Eldrazi");
    let chars = Characteristics {
        name,
        mana_cost: None,
        colors: ColorSet::new(),
        types: TypeLine::LAND.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    let eldrazi_filter = ObjectFilter::new()
        .without_colors(all_colors())
        .with_subtype_sym(eldrazi);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::spell_cost_modifier(
                NULL_OBJECT_ID,
                eldrazi_filter,
                ControllerConstraint::You,
                -2,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_activated_ability(ActivatedAbilityDef {
                text: "{7}, {T}: Search your library for a colorless creature \
                       card, reveal it, put it into your hand, then shuffle."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{7}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: tutor_colorless_creature,
            }),
    )
}

fn tutor_colorless_creature(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::TutorToHand {
        player: ctx.controller,
        filter: ObjectFilter::creature().without_colors(all_colors()),
        reveal: true,
    }]
}
