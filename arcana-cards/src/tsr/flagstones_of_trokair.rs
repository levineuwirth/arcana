// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Flagstones of Trokair — Legendary Land.
//! "{T}: Add {W}." and "When Flagstones of Trokair is put into a
//! graveyard from the battlefield, you may search your library for a
//! Plains card, put it onto the battlefield tapped, then shuffle."
//!
//! The trigger (`SelfPutIntoGraveyardFromBattlefield`: a land does not die)
//! asks first (`Effect::May`), then tutors a Plains to the battlefield tapped.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, ManaColor, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Flagstones of Trokair");
    let _plains = reg.interner_mut().intern("Plains");
    let chars = Characteristics {
        name,
        mana_cost: None,
        colors: ColorSet::new(),
        types: TypeLine::LAND.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add {W}.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_white_mana,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfPutIntoGraveyardFromBattlefield,
                intervening_if: None,
                effect: fetch_plains_tapped,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn add_white_mana(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(ManaColor::White, ctx.source)],
    }]
}

fn fetch_plains_tapped(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let plains = reg.interner().lookup("Plains").unwrap_or_default();
    // "You may search": the player is asked first, and one who declines does
    // not search or shuffle.
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::TutorToBattlefield {
            player: trig.controller,
            filter: ObjectFilter::new()
                .with_types(TypeLine::LAND.into())
                .with_subtypes_any(vec![plains]),
            tapped: true,
        }),
        otherwise: None,
    }]
}
