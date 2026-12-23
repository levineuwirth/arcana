// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Prima Vista — `{4}{U}` 5/3 Legendary Artifact — Vehicle (FIN).
//! "Flying"
//! "Whenever you cast a noncreature spell, if at least four mana was spent to cast it,
//! The Prima Vista becomes an artifact creature until end of turn."
//! "Crew 2"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Prima Vista");
    let vehicle = reg.interner_mut().intern("Vehicle");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vehicle);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(cast_noncreature_four_mana),
                intervening_if: None,
                effect: animate_until_eot,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "Crew 2".into(),
                cost: ActivationCost {
                    crew: Some(2),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: crew,
            }),
    )
}

fn cast_noncreature_four_mana(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SpellCast {
        object_id,
        controller,
        mana_spent,
        ..
    } = event
    else {
        return false;
    };
    if *mana_spent < 4 {
        return false;
    }
    let Some(src_ctrl) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    if *controller != src_ctrl {
        return false;
    }
    let noncreature = ObjectFilter::new().without_types(TypeLine::CREATURE.into());
    state
        .object_or_lki(*object_id)
        .is_some_and(|o| noncreature.matches_with_source(o, state, source, src_ctrl))
}

fn animate_until_eot(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::add_type(
            trig.source,
            trig.source,
            TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            Duration::EndOfTurn,
        ),
    }]
}

fn crew(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::add_type(
            ctx.source,
            ctx.source,
            TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            Duration::EndOfTurn,
        ),
    }]
}
