// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Marchesa, the Black Rose — `{1}{U}{B}{R}` 3/3 Legendary Human Wizard with
//! Dethrone.
//!
//! Oracle:
//! * Dethrone.
//! * Other creatures you control have dethrone. (static grant — GAP)
//! * Whenever a creature you control with a +1/+1 counter on it dies, return
//!   that card to the battlefield under your control at the beginning of the
//!   next end step.
//!
//! The trigger watches creatures you control with a +1/+1 counter dying, and
//! schedules the return of the card each became in the graveyard.

use arcana_core::effects::{DelayedWhen, Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Marchesa, the Black Rose");
    let human = reg.interner_mut().intern("Human");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{B}{R}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Dethrone],
        ..Default::default()
    };

    // GAP: static "Other creatures you control have dethrone."
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::ZoneChange {
                filter: ObjectFilter {
                    has_counter: Some(CounterKind::PlusOnePlusOne),
                    ..ObjectFilter::creature().controlled_by(ControllerConstraint::You)
                },
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            },
            intervening_if: None,
            effect: reanimate_counter_creature,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn reanimate_counter_creature(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // The card is the new object the creature became in the graveyard.
    let GameEvent::ZoneChange { new_id, .. } = &trig.trigger_event else {
        return Vec::new();
    };
    // The delayed ability is this permanent's (CR 603.7e), about that card.
    vec![Effect::ScheduleDelayedEffectOn {
        source: trig.source,
        affected: *new_id,
        controller: trig.controller,
        when: DelayedWhen::NextEndStep,
        effect: return_that_card,
    }]
}

fn return_that_card(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(card) = trig.affected else { return Vec::new(); };
    vec![Effect::ReturnFromGraveyardAs {
        target: card,
        controller: Some(trig.controller),
        tapped: false,
        transformed: false,
        counters: Vec::new(),
        becomes: Vec::new(),
    }]
}
