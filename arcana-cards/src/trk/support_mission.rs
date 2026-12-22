// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Support Mission — `{2}{G}` enchantment.
//! "Whenever a creature you control enters, put a quest counter on this
//! enchantment. Put a +1/+1 counter on that creature. If this enchantment
//! has five or more quest counters on it, instead put two +1/+1 counters
//! on that creature."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Support Mission");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: quest_buff_entering,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

fn quest_buff_entering(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let quests_after = script::source_counter_count(state, trig.source, CounterKind::Quest)
        + script::on_battlefield(state, trig.source, 1);
    let mut effects = vec![Effect::AddCounters {
        target: trig.source,
        kind: CounterKind::Quest,
        count: 1,
    }];
    if let Some(entered) = trig.entering_object() {
        let count = if quests_after >= 5 { 2 } else { 1 };
        effects.push(Effect::AddCounters {
            target: entered,
            kind: CounterKind::PlusOnePlusOne,
            count,
        });
    }
    effects
}
