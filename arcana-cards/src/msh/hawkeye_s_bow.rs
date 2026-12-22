// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hawkeye's Bow — `{R}` Artifact — Equipment.
//! Equipped creature gets +1/+0 and has reach.
//! Whenever equipped creature becomes tapped, it deals 1 damage to each opponent.
//! Equip `{1}`.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hawkeye's Bow");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{1}").expect("valid cost"))
            .with_static(vec![
                ContinuousEffect::attached_pt(
                    NULL_OBJECT_ID,
                    1,
                    0,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_keyword(
                    NULL_OBJECT_ID,
                    KeywordAbility::Reach,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::SelfBecomesTapped),
                },
                intervening_if: None,
                effect: ping_each_opponent,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn ping_each_opponent(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::Tapped { object_id } = trig.trigger_event else {
        return Vec::new();
    };
    script::opponents(state, trig.controller)
        .into_iter()
        .filter(|&p| state.player(p).is_alive())
        .map(|p| Effect::DealDamage {
            source: object_id,
            target: DamageTarget::Player(p),
            amount: 1,
        })
        .collect()
}
