// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Voice of the Blessed — `{W}{W}` 2/2 Spirit Cleric.
//! Whenever you gain life, put a +1/+1 counter on this creature.
//! As long as this creature has four or more +1/+1 counters on it, it has
//! flying and vigilance.
//! As long as this creature has ten or more +1/+1 counters on it, it has
//! indestructible.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Voice of the Blessed");
    let spirit = reg.interner_mut().intern("Spirit");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit);
    subtypes.0.insert(cleric);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::LifeGained {
                player: ControllerConstraint::You,
            },
            intervening_if: None,
            effect: add_counter,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        })
        .with_static(vec![
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::CountersAtLeast { kind: CounterKind::PlusOnePlusOne, min: 4 },
                SelfModification::GrantKeyword(KeywordAbility::Flying),
                Duration::WhileSourceOnBattlefield,
            ),
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::CountersAtLeast { kind: CounterKind::PlusOnePlusOne, min: 4 },
                SelfModification::GrantKeyword(KeywordAbility::Vigilance),
                Duration::WhileSourceOnBattlefield,
            ),
        ])
        .with_static(vec![
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::CountersAtLeast { kind: CounterKind::PlusOnePlusOne, min: 10 },
                SelfModification::GrantKeyword(KeywordAbility::Indestructible),
                Duration::WhileSourceOnBattlefield,
            ),
        ]),
    )
}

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
