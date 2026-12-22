// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cunning Evasion — `{1}{U}` enchantment.
//! "Whenever a creature you control becomes blocked, you may return it to its
//! owner's hand."

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cunning Evasion");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(
                    your_creature_becomes_blocked,
                ),
                intervening_if: None,
                effect: may_return_blocked_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

fn your_creature_becomes_blocked(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::CreatureBlocked { attacker, .. } = event else {
        return false;
    };
    let Some(ctrl) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    state
        .object_or_lki(*attacker)
        .is_some_and(|o| o.controller == ctrl && state.is_creature_now(*attacker))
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
