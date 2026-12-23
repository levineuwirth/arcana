// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Zidane, Tantalus Thief — `{3}{R}{W}` 3/3 Legendary Creature — Human Mutant Scout (FIN).
//! "When Zidane enters, gain control of target creature an opponent controls until end of
//! turn. Untap it. It gains lifelink and haste until end of turn."
//! "Whenever an opponent gains control of a permanent from you, you create a Treasure token."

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
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Zidane, Tantalus Thief");
    let human = reg.interner_mut().intern("Human");
    let mutant = reg.interner_mut().intern("Mutant");
    let scout = reg.interner_mut().intern("Scout");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(mutant);
    subtypes.0.insert(scout);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: threaten_on_etb,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(opponent_gains_control_from_you),
                intervening_if: None,
                effect: create_treasure,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn threaten_on_etb(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::ChangeControlEot {
            target: *id,
            new_controller: trig.controller,
        },
        Effect::Untap { target: *id },
        Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Lifelink,
            duration: Duration::EndOfTurn,
        },
        Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Haste,
            duration: Duration::EndOfTurn,
        },
    ]
}

fn opponent_gains_control_from_you(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::ControlChanged {
        object_id,
        old,
        new_ctrl,
    } = event
    else {
        return false;
    };
    if *old == *new_ctrl
        || !state
            .object_or_lki(*object_id)
            .is_some_and(|o| o.zone.is_battlefield())
    {
        return false;
    }
    if *object_id == source {
        // Zidane itself changed control; its controller has already updated to
        // `new_ctrl` by trigger-collection time, so the former controller (`old`)
        // is the player who lost control (2025-06-06 ruling).
        return true;
    }
    state
        .object_or_lki(source)
        .is_some_and(|o| o.controller == *old)
}

fn create_treasure(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let recipient = match &trig.trigger_event {
        GameEvent::ControlChanged { old, .. } => *old,
        _ => trig.controller,
    };
    vec![Effect::CreateCommodityToken {
        controller: recipient,
        kind: CommodityToken::Treasure,
        count: 1,
    }]
}
