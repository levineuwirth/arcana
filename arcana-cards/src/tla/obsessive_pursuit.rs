// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Obsessive Pursuit — `{1}{B}` Enchantment.
//! "When this enchantment enters and at the beginning of your upkeep, you lose 1
//! life and create a Clue token. (It's an artifact with "{2}, Sacrifice this
//! token: Draw a card.")
//! Whenever you attack, put X +1/+1 counters on target attacking creature, where
//! X is the number of permanents you've sacrificed this turn. If X is three or
//! more, that creature gains lifelink until end of turn."

use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, CounterKind, PlayerId, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Obsessive Pursuit");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            // "When this enchantment enters and at the beginning of your upkeep":
            // one ability with two trigger events, so one definition for each.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: lose_life_and_investigate,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: lose_life_and_investigate,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 3,
                trigger_condition: TriggerCondition::Custom(you_attack),
                intervening_if: None,
                effect: counters_on_attacker,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(ObjectFilter::creature().attacking_only()),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

fn lose_life_and_investigate(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::LoseLife { player: trig.controller, amount: 1 },
        Effect::CreateCommodityToken {
            controller: trig.controller,
            kind: CommodityToken::Clue,
            count: 1,
        },
    ]
}

/// "Whenever you attack": once for the whole declaration, however many
/// creatures attack. The active player is the one who attacks (CR 508.1).
fn you_attack(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::AttacksDeclared { attackers } if !attackers.is_empty())
        && state
            .object_or_lki(source)
            .is_some_and(|o| o.controller == state.active_player())
}

/// The number of permanents `you` have sacrificed this turn, tokens included.
fn sacrificed_this_turn(state: &GameState, you: PlayerId) -> u32 {
    let start = state.turn_event_log_start.min(state.event_log.len());
    state.event_log[start..]
        .iter()
        .filter(|ev| matches!(ev, GameEvent::Sacrifice { player, .. } if *player == you))
        .count() as u32
}

fn counters_on_attacker(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let x = sacrificed_this_turn(state, trig.controller);
    let mut effects = Vec::new();
    if x > 0 {
        effects.push(Effect::AddCounters {
            target: *id,
            kind: CounterKind::PlusOnePlusOne,
            count: x,
        });
    }
    if x >= 3 {
        effects.push(Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Lifelink,
            duration: Duration::EndOfTurn,
        });
    }
    effects
}
