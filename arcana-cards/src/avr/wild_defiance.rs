// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Wild Defiance — `{2}{G}` enchantment.
//! "Whenever a creature you control becomes the target of an instant or
//! sorcery spell, that creature gets +3/+3 until end of turn."

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Wild Defiance");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(
                    creature_you_control_targeted_by_instant_or_sorcery,
                ),
                intervening_if: None,
                effect: pump_targeted_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

fn creature_you_control_targeted_by_instant_or_sorcery(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::BecomesTarget {
        target,
        source: targeting_id,
        ..
    } = event
    else {
        return false;
    };
    let Some(you) = state.objects.get(source).map(|o| o.controller) else {
        return false;
    };
    let your_creature =
        ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let is_your_creature = state
        .objects
        .get(*target)
        .is_some_and(|o| o.zone.is_battlefield() && your_creature.matches(o, state, you));
    if !is_your_creature {
        return false;
    }
    state.find_stack_entry(*targeting_id).is_some_and(|entry| match &entry.kind {
        StackEntryKind::Spell { characteristics, .. } => {
            characteristics.types.is_instant() || characteristics.types.is_sorcery()
        }
        _ => false,
    })
}

fn pump_targeted_creature(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::BecomesTarget { target, .. } = trig.trigger_event else {
        return Vec::new();
    };
    vec![Effect::Pump {
        target,
        power: 3,
        toughness: 3,
        duration: Duration::EndOfTurn,
        keywords: vec![],
    }]
}
