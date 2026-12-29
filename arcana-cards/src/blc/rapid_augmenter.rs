// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rapid Augmenter — `{1}{U}{R}` Creature — Otter Artificer 1/3.
//!
//! Haste
//! Whenever another creature you control with base power 1 enters, it gains
//! haste until end of turn.
//! Whenever another creature you control enters, if it wasn't cast, put a +1/+1
//! counter on this creature and this creature can't be blocked this turn.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rapid Augmenter");
    let otter = reg.interner_mut().intern("Otter");
    let artificer = reg.interner_mut().intern("Artificer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(otter);
    subtypes.0.insert(artificer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{R}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Haste],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(another_with_base_power_one_enters),
                intervening_if: None,
                effect: grant_haste_to_entering,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(another_enters_uncast),
                intervening_if: None,
                effect: counter_and_unblockable,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// The creature of yours other than this one that `event` says entered, and
/// whether it was cast.
fn another_of_yours_enters(event: &GameEvent, s: &GameState, src: ObjectId) -> Option<(ObjectId, bool)> {
    let GameEvent::EntersBattlefield { object_id, was_cast, .. } = event else { return None };
    let another = ObjectFilter::creature().controlled_by(ControllerConstraint::You).excluding_source();
    script::matches_filter(s, *object_id, &another, src).then_some((*object_id, *was_cast))
}

/// "Whenever another creature you control enters, if it wasn't cast".
fn another_enters_uncast(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    another_of_yours_enters(event, s, src).is_some_and(|(_, was_cast)| !was_cast)
}

/// "Whenever another creature you control with base power 1 enters".
fn another_with_base_power_one_enters(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    another_of_yours_enters(event, s, src).is_some_and(|(id, _)| script::base_power(s, id) == Some(1))
}

fn grant_haste_to_entering(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(id) = trig.entering_object() else {
        return Vec::new();
    };
    // "another creature" — don't grant to this creature itself.
    if id == trig.source {
        return Vec::new();
    }
    vec![Effect::GrantKeyword {
        target: id,
        keyword: KeywordAbility::Haste,
        duration: Duration::EndOfTurn,
    }]
}

fn counter_and_unblockable(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::AddCounters { target: trig.source, kind: CounterKind::PlusOnePlusOne, count: 1 },
        Effect::CantBeBlocked { target: trig.source, duration: Duration::EndOfTurn },
    ]
}
