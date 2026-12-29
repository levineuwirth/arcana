// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Shadow Urchin — `{2}{B/R}` 3/4 black/red Ouphe.
//! Whenever this creature attacks, blight 1. (Put a -1/-1 counter on a
//! creature you control.)
//! Whenever a creature you control with one or more counters on it dies,
//! exile that many cards from the top of your library. Until your next end
//! step, you may play those cards.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, PlayUntil};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Shadow Urchin");
    let ouphe = reg.interner_mut().intern("Ouphe");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(ouphe);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B/R}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            // Whenever this creature attacks, blight 1.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: blight_one,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            // Whenever a creature you control with one or more counters on it
            // dies, exile that many cards ...; until your next end step, you
            // may play those cards.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You).with_any_counter(),
                    from: Some(Zone::Battlefield),
                    to: Zone::Graveyard(0),
                },
                intervening_if: None,
                effect: impulse_on_counter_death,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// Blight doesn't target: the creature is chosen as the ability resolves.
fn blight_one(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let yours = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let options = script::ids_matching(state, &yours, trig.controller).into_iter().map(|id| {
        let name = script::name_of(state, id).and_then(|n| reg.interner().resolve(n)).unwrap_or("A creature");
        (name.to_string(), Effect::AddCounters { target: id, kind: CounterKind::MinusOneMinusOne, count: 1 })
    }).collect();
    vec![Effect::ChooseOne { chooser: trig.controller, options }]
}

/// As many cards as it had counters, of any kind, as it last existed.
fn impulse_on_counter_death(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(died) = trig.dying_object().and_then(|id| state.object_or_lki(id)) else { return Vec::new(); };
    vec![Effect::ExileTopMayPlay {
        player: trig.controller,
        count: died.counters.values().sum(),
        until: PlayUntil::YourNextEndStep,
    }]
}
