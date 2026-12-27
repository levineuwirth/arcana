// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pippin, Warden of Isengard — `{B}{G}` legendary 2/2 Halfling Advisor.
//! `{1}, {T}: Create a Food token.`
//! `{T}, Sacrifice four Foods: Other creatures you control get +3/+3 and gain
//! haste until end of turn. Activate only as a sorcery.`
//! Partner with Merry is not expressible.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::effects::CommodityToken;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pippin, Warden of Isengard");
    let food = reg.interner_mut().intern("Food");
    let halfling = reg.interner_mut().intern("Halfling");
    let advisor = reg.interner_mut().intern("Advisor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(halfling);
    subtypes.0.insert(advisor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    // GAP: "Partner with Merry, Warden of Isengard" — Partner is not an
    // available KeywordAbility, and the optional may-tutor-by-name-into-hand
    // ETB has no expressible "target player MAY search" primitive.
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{1}, {T}: Create a Food token.".into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{1}").expect("valid cost"),
                tap: true,
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: make_food,
        })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Sacrifice four Foods: Other creatures you control get +3/+3 and gain haste until end of turn. Activate only as a sorcery.".into(),
                cost: ActivationCost {
                    tap: true,
                    sacrifice_other: Some(ObjectFilter::new().with_subtype_sym(food)),
                    sacrifice_other_count: 4,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: rally_others,
            }),
    )
}

fn make_food(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::CreateCommodityToken {
        controller: ctx.controller,
        kind: CommodityToken::Food,
        count: 1,
    }]
}

fn rally_others(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let yours = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    script::ids_matching(state, &yours, ctx.controller).into_iter()
        .filter(|&id| id != ctx.source)
        .map(|target| Effect::Pump {
            target, power: 3, toughness: 3, duration: Duration::EndOfTurn, keywords: vec![KeywordAbility::Haste],
        })
        .collect()
}
