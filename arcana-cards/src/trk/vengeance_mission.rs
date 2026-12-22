// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vengeance Mission — `{2}{B}` enchantment.
//! "Whenever a creature dies, put a quest counter on this enchantment.
//! Target opponent loses 1 life. That player loses 2 life instead if there
//! are seven or more quest counters on this enchantment."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vengeance Mission");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature(),
                    from: Some(Zone::Battlefield),
                    to: Zone::Graveyard(0),
                },
                intervening_if: None,
                effect: quest_drain_opponent,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement::target_opponent()],
            },
        ),
    )
}

fn quest_drain_opponent(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(opp)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let quests_after = script::source_counter_count(state, trig.source, CounterKind::Quest)
        + script::on_battlefield(state, trig.source, 1);
    let loss = if quests_after >= 7 { 2 } else { 1 };
    vec![
        Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::Quest,
            count: 1,
        },
        Effect::LoseLife {
            player: *opp,
            amount: loss,
        },
    ]
}
