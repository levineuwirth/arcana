// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dancing from Dark to Dawn — `{3}{G}{G}` enchantment.
//! "Whenever you cast a creature spell, put X +1/+1 counters on target
//! creature you control, where X is that spell's mana value.
//! Landfall — Whenever a land you control enters, create a 2/2 green Bear
//! creature token."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dancing from Dark to Dawn");
    let _bear = reg.interner_mut().intern("Bear");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(ObjectFilter::creature()),
                    caster: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: cast_creature_counters,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::new()
                        .with_types(TypeLine::LAND.into())
                        .controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: landfall_bear_token,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn cast_creature_counters(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(target_id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let GameEvent::SpellCast { object_id, .. } = &trig.trigger_event else {
        return Vec::new();
    };
    let mv = if let Some(se) = state.find_stack_entry(*object_id) {
        se.characteristics()
            .and_then(|c| c.mana_cost.as_ref())
            .map_or(0, |mc| mc.mana_value_with_x(se.x_value.unwrap_or(0)))
    } else {
        state
            .object_or_lki(*object_id)
            .map_or(0, |o| o.characteristics.mana_value())
    };
    if mv == 0 {
        return Vec::new();
    }
    vec![Effect::AddCounters {
        target: *target_id,
        kind: CounterKind::PlusOnePlusOne,
        count: mv,
    }]
}

fn landfall_bear_token(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let bear = reg.interner().lookup("Bear").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bear);
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: bear,
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            keywords: vec![],
            abilities: vec![],
        },
    }]
}
