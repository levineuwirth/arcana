// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dr. Leonard "Bones" McCoy — `{1}{G}{G}` 3/2 Legendary Human Doctor.
//! Flash.
//! When Dr. McCoy enters, choose one —
//! • Return target non-Doctor permanent card from your graveyard to your hand.
//! • Choose up to one other target creature. When it dies this turn, return
//!   that card to the battlefield under its owner's control with a +1/+1 counter
//!   on it at the beginning of the next end step.

use arcana_core::effects::{DelayedWhen, Effect, FloatingUntil, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dr. Leonard \"Bones\" McCoy");
    let human = reg.interner_mut().intern("Human");
    let doctor = reg.interner_mut().intern("Doctor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(doctor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };

    let permanent_types = TypeLine(
        TypeLine::ARTIFACT
            | TypeLine::BATTLE
            | TypeLine::CREATURE
            | TypeLine::ENCHANTMENT
            | TypeLine::LAND
            | TypeLine::PLANESWALKER,
    );

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: unused_modal_fallback,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Return target non-Doctor permanent card from your graveyard to your hand.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Card {
                                zone: Zone::Graveyard(0),
                                filter: ObjectFilter::new()
                                    .with_types_any(permanent_types)
                                    .without_subtype_sym(doctor)
                                    .controlled_by(ControllerConstraint::You),
                            },
                            count: TargetCount::Exactly(1),
                            controller: None,
                        }],
                        effect: mode_return_non_doctor_permanent,
                    },
                    TriggerMode {
                        description: "Choose up to one other target creature. When it dies this turn, return that card to the battlefield under its owner's control with a +1/+1 counter on it at the beginning of the next end step.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::creature().excluding_source(),
                            ),
                            count: TargetCount::UpTo(1),
                            controller: None,
                        }],
                        effect: mode_save_creature_this_turn,
                    },
                ],
            ),
    )
}

fn unused_modal_fallback(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn mode_return_non_doctor_permanent(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ReturnFromGraveyardToHand { target: *id }]
}

fn mode_save_creature_this_turn(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ScheduleFloatingTrigger {
        source: *id,
        controller: trig.controller,
        condition: TriggerCondition::SelfDies,
        effect: on_chosen_creature_dies,
        until: FloatingUntil::EndOfTurn,
    }]
}

fn on_chosen_creature_dies(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(dying) = trig.dying_object() else {
        return Vec::new();
    };
    let Some(gy_id) = state.event_log.iter().rev().find_map(|e| match e {
        GameEvent::ZoneChange {
            object_id,
            to: Zone::Graveyard(_),
            new_id,
            ..
        } if *object_id == dying => Some(*new_id),
        _ => None,
    }) else {
        return Vec::new();
    };
    // GAP: the delayed ability should be Dr. McCoy's (CR 603.7e). It is
    // made here by a floating trigger, which watches its own source (the
    // chosen creature) and so cannot keep the card that made it; the card
    // in the graveyard stays in the source slot, which the return reads.
    vec![Effect::ScheduleDelayedEffect {
        source: gy_id,
        controller: trig.controller,
        when: DelayedWhen::NextEndStep,
        effect: return_at_end_step,
    }]
}

fn return_at_end_step(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnFromGraveyardAs {
        target: trig.source,
        controller: None,
        tapped: false,
        transformed: false,
        counters: vec![(CounterKind::PlusOnePlusOne, 1)],
        becomes: Vec::new(),
    }]
}
