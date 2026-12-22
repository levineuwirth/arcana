// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Quest for the Gemblades — `{1}{G}` enchantment.
//! "Whenever a creature you control deals combat damage to a creature, you may
//! put a quest counter on this enchantment."
//! "Remove a quest counter from this enchantment and sacrifice it: Put four
//! +1/+1 counters on target creature."

use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Quest for the Gemblades");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(
                    your_creature_deals_combat_damage_to_creature,
                ),
                intervening_if: None,
                effect: may_add_quest_counter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "Remove a quest counter from this enchantment and sacrifice it: Put four +1/+1 counters on target creature.".into(),
                cost: ActivationCost {
                    remove_self_counter: Some((CounterKind::Quest, 1)),
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: add_four_counters,
            }),
    )
}

fn your_creature_deals_combat_damage_to_creature(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::DamageDealt {
        source: dmg_src,
        target: DamageTarget::Object(tid),
        amount,
        is_combat: true,
    } = event
    else {
        return false;
    };
    if *amount == 0 {
        return false;
    }
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    let Some(src_obj) = state.object_or_lki(*dmg_src) else {
        return false;
    };
    if src_obj.controller != you {
        return false;
    }
    let src_is_creature = state
        .last_known_characteristics(*dmg_src)
        .map(|c| c.types.is_creature())
        .unwrap_or_else(|| state.is_creature_now(*dmg_src));
    if !src_is_creature {
        return false;
    }
    state
        .last_known_characteristics(*tid)
        .map(|c| c.types.is_creature())
        .unwrap_or_else(|| state.is_creature_now(*tid))
}

fn may_add_quest_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::Quest,
            count: 1,
        }),
        otherwise: None,
    }]
}

fn add_four_counters(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::PlusOnePlusOne,
        count: 4,
    }]
}
