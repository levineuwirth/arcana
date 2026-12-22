// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gleaming Splendor — `{1}{W}` enchantment.
//! "Whenever an opponent draws their second card each turn, you create a
//! Treasure token.
//! {2}{W}: Two target players each draw a card."

use arcana_core::effects::{CommodityToken, Effect};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gleaming Splendor");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(opponent_draws_second_card_this_turn),
                intervening_if: None,
                effect: create_treasure,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{W}: Two target players each draw a card.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{W}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Player,
                    count: TargetCount::Exactly(2),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: two_players_draw,
            }),
    )
}

fn opponent_draws_second_card_this_turn(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::DrawCard { player, object_id } = event else {
        return false;
    };
    let Some(you) = state.objects.get(source).map(|o| o.controller) else {
        return false;
    };
    if *player == you {
        return false;
    }
    let start = state.turn_event_log_start.min(state.event_log.len());
    let mut draws_by_player = 0u32;
    for ev in &state.event_log[start..] {
        if let GameEvent::DrawCard {
            player: p,
            object_id: oid,
        } = ev
        {
            if p == player {
                draws_by_player += 1;
                if oid == object_id {
                    return draws_by_player == 2;
                }
            }
        }
    }
    false
}

fn create_treasure(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::CreateCommodityToken {
        controller: trig.controller,
        kind: CommodityToken::Treasure,
        count: 1,
    }]
}

fn two_players_draw(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    for choice in &ctx.targets.targets {
        if let TargetChoice::Player(p) = choice {
            if *p < state.num_players() {
                effects.push(Effect::DrawCards {
                    player: *p,
                    count: 1,
                });
            }
        }
    }
    effects
}
