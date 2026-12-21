// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Enduring Scalelord — `{4}{G}{W}` 4/4 Dragon with Flying.
//!
//! "Whenever one or more +1/+1 counters are put on another creature you
//! control, you may put a +1/+1 counter on this creature."
//!
//! Modeled as a `CounterAdded` trigger watching +1/+1 counters added to
//! any creature you control. GAP (minor): the "another" self-exclusion
//! isn't expressible on the watcher filter; the "you may" optional is
//! resolved as an always-take counter placement.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerSelf, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Enduring Scalelord");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dragon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            // "ANOTHER creature you control" — AnotherMatching excludes the
            // source. Mandatory: the effect adds a +1/+1 counter to this
            // creature, so AnyMatching (incl. self) would re-fire on its own
            // counter forever (random-game harness battle seed 1000523; cf.
            // Wildwood Scourge / engine #60).
            trigger_condition: TriggerCondition::CounterAdded {
                on: TriggerSelf::AnotherMatching(
                    arcana_core::targets::ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                ),
                kind: Some(CounterKind::PlusOnePlusOne),
                chapter: None,
            },
            intervening_if: None,
            effect: add_counter_self,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn add_counter_self(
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
