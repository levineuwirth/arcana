// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Grazilaxx, Illithid Scholar — `{1}{U}{U}` 3/2 Legendary Horror.
//! "Whenever a creature you control becomes blocked, you may return it to its
//! owner's hand.
//! Whenever one or more creatures you control deal combat damage to a player,
//! draw a card."

use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Grazilaxx, Illithid Scholar");
    let horror = reg.interner_mut().intern("Horror");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horror);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(your_creature_becomes_blocked),
                intervening_if: None,
                effect: may_return_blocked_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(
                    one_or_more_your_creatures_deal_combat_damage_to_player,
                ),
                intervening_if: None,
                effect: combat_damage_draw_card,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn is_creature_controlled_by(state: &GameState, id: ObjectId, controller: u8) -> bool {
    let Some(obj) = state.object_or_lki(id) else {
        return false;
    };
    if obj.controller != controller {
        return false;
    }
    if state.objects.get(id).is_some() {
        state.is_creature_now(id)
    } else {
        state
            .last_known_characteristics(id)
            .map_or(obj.is_creature(), |c| c.types.is_creature())
    }
}

fn your_creature_becomes_blocked(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::CreatureBlocked { attacker, .. } = event else {
        return false;
    };
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    is_creature_controlled_by(state, *attacker, you)
}

fn may_return_blocked_creature(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::CreatureBlocked { attacker, .. } = &trig.trigger_event else {
        return Vec::new();
    };
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::ReturnToHand { target: *attacker }),
        otherwise: None,
    }]
}

fn one_or_more_your_creatures_deal_combat_damage_to_player(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::DamageDealt {
        source: dmg_src,
        target: DamageTarget::Player(damaged_player),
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
    if !is_creature_controlled_by(state, *dmg_src, you) {
        return false;
    }
    // Fire only once per (combat damage step, damaged player): match the first
    // qualifying DamageDealt event in the current step's event slice.
    let step_start = state
        .event_log
        .iter()
        .rposition(|e| matches!(e, GameEvent::StepBegins { .. }))
        .map(|idx| idx + 1)
        .unwrap_or(state.turn_event_log_start.min(state.event_log.len()));
    let first_src = state.event_log[step_start..].iter().find_map(|e| match e {
        GameEvent::DamageDealt {
            source: s,
            target: DamageTarget::Player(p),
            amount: a,
            is_combat: true,
        } if *p == *damaged_player && *a > 0 && is_creature_controlled_by(state, *s, you) => {
            Some(*s)
        }
        _ => None,
    });
    first_src == Some(*dmg_src)
}

fn combat_damage_draw_card(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: trig.controller,
        count: 1,
    }]
}
