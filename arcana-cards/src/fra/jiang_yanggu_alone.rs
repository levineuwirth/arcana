// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Jiang Yanggu, Alone — `{4}{R}` 4/4 legendary red Human Berserker.
//! Menace
//! Whenever a creature you control attacks a player alone, discard a card,
//! then draw a card. Then put a +1/+1 counter on that creature for each card
//! you've discarded this turn.

use arcana_core::combat::DefendingEntity;
use arcana_core::effects::{DiscardChoice, Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Jiang Yanggu, Alone");
    let human = reg.interner_mut().intern("Human");
    let berserker = reg.interner_mut().intern("Berserker");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(berserker);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_triggered_ability(
        TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(creature_you_control_attacks_player_alone),
            intervening_if: None,
            effect: rummage_and_grow_attacker,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        },
    ))
}

fn creature_you_control_attacks_player_alone(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::AttacksDeclared { attackers } = event else {
        return false;
    };
    if attackers.len() != 1 {
        return false;
    }
    let decl = &attackers[0];
    if !matches!(decl.defending, DefendingEntity::Player(_)) {
        return false;
    }
    let Some(src_ctrl) = state.objects.get(source).map(|o| o.controller) else {
        return false;
    };
    state
        .objects
        .get(decl.attacker)
        .is_some_and(|o| o.controller == src_ctrl && state.is_creature_now(o.id))
}

fn rummage_and_grow_attacker(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(attacker) = trig.lone_attacker() else {
        return Vec::new();
    };
    let will_discard = u32::from(script::hand_size(state, trig.controller) > 0);
    let total_discarded = script::cards_discarded_this_turn(state, trig.controller) + will_discard;

    let mut effects = vec![
        Effect::Discard {
            player: trig.controller,
            count: 1,
            choice: DiscardChoice::ControllerChooses,
        },
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
    ];
    if total_discarded > 0 {
        effects.push(Effect::AddCounters {
            target: attacker,
            kind: CounterKind::PlusOnePlusOne,
            count: total_discarded,
        });
    }
    effects
}
