// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bejeweled Warg — `{1}{G}` 3/2 Wolf with Trample.
//! Whenever this creature deals combat damage to a player, choose one —
//! • Put a +1/+1 counter on target Wolf you control.
//! • Create a Treasure token.

use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bejeweled Warg");
    let wolf = reg.interner_mut().intern("Wolf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wolf);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(self_deals_combat_damage_to_player),
                intervening_if: None,
                effect: modal_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Put a +1/+1 counter on target Wolf you control.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::permanent()
                                    .with_subtype_sym(wolf)
                                    .controlled_by(ControllerConstraint::You),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        }],
                        effect: mode_counter_on_wolf,
                    },
                    TriggerMode {
                        description: "Create a Treasure token.".into(),
                        target_requirements: Vec::new(),
                        effect: mode_create_treasure,
                    },
                ],
            ),
    )
}

fn self_deals_combat_damage_to_player(
    event: &GameEvent,
    _state: &GameState,
    source: ObjectId,
) -> bool {
    matches!(
        event,
        GameEvent::DamageDealt {
            source: dmg_src,
            target: DamageTarget::Player(_),
            amount,
            is_combat: true,
        } if *dmg_src == source && *amount > 0
    )
}

fn modal_placeholder(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn mode_counter_on_wolf(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}

fn mode_create_treasure(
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
