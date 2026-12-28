// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Frostweb Spider — `{2}{G}` 1/3 Snow Spider with Reach.
//! Whenever this creature blocks a creature with flying, put a +1/+1 counter
//! on this creature at end of combat.
//! The trigger is the block of an attacker that has flying as blockers are
//! declared. It schedules the counter for the next end of combat
//! (`DelayedWhen::NextEndOfCombat`).

use arcana_core::effects::{DelayedWhen, Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Frostweb Spider");
    let spider = reg.interner_mut().intern("Spider");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spider);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::SNOW),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Reach],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(blocks_a_flyer),
                intervening_if: None,
                effect: counter_at_end_of_combat,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "Whenever this creature blocks a creature with flying": the declaration
/// of this creature as a blocker of an attacker that has flying then.
fn blocks_a_flyer(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::CreatureBlocks { blocker, attacker }
        if *blocker == source && state.has_keyword(*attacker, &KeywordAbility::Flying))
}

/// "Put a +1/+1 counter on this creature at end of combat."
fn counter_at_end_of_combat(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ScheduleDelayedEffect {
        source: trig.source,
        controller: trig.controller,
        when: DelayedWhen::NextEndOfCombat,
        effect: add_counter,
    }]
}

/// The delayed ability, at end of combat: the creature it was made for gets the
/// counter. One that has left the battlefield since is a new object and is
/// not touched (CR 400.7).
fn add_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: trig.source,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
