// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Skyknight Squire — `{1}{W}` 1/1 Cat Scout.
//!
//! Oracle:
//! * Whenever another creature you control enters, put a +1/+1 counter
//!   on this creature.
//! * As long as this creature has three or more +1/+1 counters on it,
//!   it has flying and is a Knight in addition to its other types.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Skyknight Squire");
    let cat = reg.interner_mut().intern("Cat");
    let scout = reg.interner_mut().intern("Scout");
    let knight = reg.interner_mut().intern("Knight");
    let mut knighted = SubtypeSet::default();
    knighted.0.insert(knight);
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(cat);
    subtypes.0.insert(scout);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::ZoneChange {
                filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You).excluding_source(),
                from: None,
                to: Zone::Battlefield,
            },
            intervening_if: None,
            effect: creature_etb_add_counter,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        })
        .with_static(vec![
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::CountersAtLeast { kind: CounterKind::PlusOnePlusOne, min: 3 },
                SelfModification::GrantKeyword(KeywordAbility::Flying),
                Duration::WhileSourceOnBattlefield,
            ),
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::CountersAtLeast { kind: CounterKind::PlusOnePlusOne, min: 3 },
                SelfModification::AddSubtypes(knighted),
                Duration::WhileSourceOnBattlefield,
            ),
        ]),
    )
}

fn creature_etb_add_counter(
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
