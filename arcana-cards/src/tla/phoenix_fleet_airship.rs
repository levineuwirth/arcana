// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Phoenix Fleet Airship — `{2}{B}{B}` 4/4 artifact — Vehicle.
//! "Flying
//! At the beginning of your end step, if you sacrificed a permanent this
//! turn, create a token that's a copy of this Vehicle.
//! As long as you control eight or more permanents named Phoenix Fleet
//! Airship, this Vehicle is an artifact creature.
//! Crew 1"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Phoenix Fleet Airship");
    let vehicle = reg.interner_mut().intern("Vehicle");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vehicle);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };
    // "This Vehicle", while the count holds.
    let this_vehicle_in_a_fleet = ObjectFilter {
        custom: Some(controller_has_eight_of_its_name),
        ..ObjectFilter::this_object()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(you_sacrificed_a_permanent_this_turn),
                effect: copy_this_vehicle,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_static(vec![ContinuousEffect::filtered_add_type(
                NULL_OBJECT_ID,
                this_vehicle_in_a_fleet,
                TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
                Duration::WhileSourceOnBattlefield,
            )])
            .with_activated_ability(ActivatedAbilityDef {
                text: "Crew 1".into(),
                cost: ActivationCost { crew: Some(1), ..ActivationCost::default() },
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

/// The name counted is the one this Vehicle has, printed or copied: Phoenix
/// Fleet Airship. Reads objects alone, as a filter in a continuous effect must
/// (`arcana_core::char_cache`, the card-function read rule).
fn controller_has_eight_of_its_name(this: &GameObject, state: &GameState) -> bool {
    let of_its_name = ObjectFilter {
        name: Some(this.characteristics.name),
        ..ObjectFilter::permanent().controlled_by(ControllerConstraint::You)
    };
    script::count_matching(state, &of_its_name, this.controller) >= 8
}

/// Any permanent, sacrificed for a cost or an effect, tokens included.
fn you_sacrificed_a_permanent_this_turn(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    let start = state.turn_event_log_start.min(state.event_log.len());
    state.event_log[start..]
        .iter()
        .any(|ev| matches!(ev, GameEvent::Sacrifice { player, .. } if *player == you))
}

/// A Vehicle that has left is copied as it last existed (CR 608.2h). The copy
/// is of its copiable values, so a crewed Airship's token is no creature.
fn copy_this_vehicle(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::CopyPermanentFor { target: trig.source, controller: trig.controller }]
}

fn crew(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::AddType {
        target: ctx.source,
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        duration: Duration::EndOfTurn,
    }]
}
