// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Oath of Kaya — `{1}{W}{B}` legendary enchantment.
//! "When Oath of Kaya enters, it deals 3 damage to any target and you gain 3
//! life. Whenever an opponent attacks a planeswalker you control with one or
//! more creatures, Oath of Kaya deals 2 damage to that player and you gain 2
//! life."

use arcana_core::combat::DefendingEntity;
use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Oath of Kaya");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{B}").expect("valid cost")),
        colors: ColorSet::white() | ColorSet::black(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_helix,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement::any_target()],
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(
                    opponent_attacks_your_planeswalker,
                ),
                intervening_if: None,
                effect: punish_planeswalker_attacker,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_helix(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let dt = match target {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => {
            DamageTarget::Object(*id)
        }
        TargetChoice::Player(p) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => {
            DamageTarget::Player(*p)
        }
    };
    vec![
        Effect::DealDamage {
            source: trig.source,
            target: dt,
            amount: 3,
        },
        Effect::GainLife {
            player: trig.controller,
            amount: 3,
        },
    ]
}

fn opponent_attacks_your_planeswalker(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::AttacksDeclared { attackers } = event else {
        return false;
    };
    let Some(controller) = state.objects.get(source).map(|o| o.controller) else {
        return false;
    };
    attackers.iter().any(|decl| {
        let DefendingEntity::Planeswalker(pw_id) = decl.defending else {
            return false;
        };
        let attacker_is_opponent = state
            .objects
            .get(decl.attacker)
            .is_some_and(|o| o.controller != controller);
        let pw_is_yours = state
            .objects
            .get(pw_id)
            .is_some_and(|o| o.controller == controller);
        attacker_is_opponent && pw_is_yours
    })
}

fn punish_planeswalker_attacker(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::AttacksDeclared { attackers } = &trig.trigger_event else {
        return Vec::new();
    };
    let mut attacking_opponents: Vec<PlayerId> = Vec::new();
    for decl in attackers {
        let DefendingEntity::Planeswalker(pw_id) = decl.defending else {
            continue;
        };
        let Some(attacker_ctrl) = state
            .object_or_lki(decl.attacker)
            .map(|o| o.controller)
        else {
            continue;
        };
        if attacker_ctrl == trig.controller {
            continue;
        }
        let pw_is_yours = state
            .object_or_lki(pw_id)
            .is_some_and(|o| o.controller == trig.controller);
        if !pw_is_yours {
            continue;
        }
        if !attacking_opponents.contains(&attacker_ctrl) {
            attacking_opponents.push(attacker_ctrl);
        }
    }
    let mut effects = Vec::new();
    for attacker_ctrl in attacking_opponents {
        effects.push(Effect::DealDamage {
            source: trig.source,
            target: DamageTarget::Player(attacker_ctrl),
            amount: 2,
        });
        effects.push(Effect::GainLife {
            player: trig.controller,
            amount: 2,
        });
    }
    effects
}
