// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Beastmaster Ascension — `{2}{G}` enchantment.
//! "Whenever a creature you control attacks, you may put a quest counter on this enchantment."
//! "As long as this enchantment has seven or more quest counters on it, creatures you control get +5/+5."

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Beastmaster Ascension");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::CreatureAttacks {
                    filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                },
                intervening_if: None,
                effect: may_add_quest_counter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_static(vec![ContinuousEffect::filtered_pump_dynamic(
                NULL_OBJECT_ID,
                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                quest_anthem_bonus,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}

fn may_add_quest_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::Quest,
            count: 1,
        }),
        otherwise: None,
    }]
}

fn quest_anthem_bonus(state: &GameState, source: ObjectId) -> (i32, i32) {
    if conditions::source_counters_at_least(state, source, CounterKind::Quest, 7) {
        (5, 5)
    } else {
        (0, 0)
    }
}
