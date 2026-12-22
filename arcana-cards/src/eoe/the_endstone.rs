// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Endstone — `{7}` legendary artifact.
//! "Whenever you play a land or cast a spell, draw a card.
//! At the beginning of your end step, your life total becomes half your
//! starting life total, rounded up."

use arcana_core::effects::Effect;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Endstone");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{7}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(you_play_land_or_cast_spell),
                intervening_if: None,
                effect: draw_a_card,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: set_life_half_starting,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn you_play_land_or_cast_spell(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    match event {
        GameEvent::SpellCast { controller, .. } => *controller == you,
        GameEvent::ZoneChange {
            to: Zone::Battlefield,
            new_id,
            cause: MoveCause::PlayLand,
            ..
        } => state.object_or_lki(*new_id).is_some_and(|o| o.controller == you),
        _ => false,
    }
}

fn draw_a_card(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: trig.controller,
        count: 1,
    }]
}

fn set_life_half_starting(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let target_life = (state.format.starting_life.max(0) as u32).div_ceil(2) as i64;
    let current = state.player(trig.controller).life as i64;
    if current < target_life {
        vec![Effect::GainLife {
            player: trig.controller,
            amount: (target_life - current).min(u32::MAX as i64) as u32,
        }]
    } else if current > target_life {
        vec![Effect::LoseLife {
            player: trig.controller,
            amount: (current - target_life).min(u32::MAX as i64) as u32,
        }]
    } else {
        Vec::new()
    }
}
