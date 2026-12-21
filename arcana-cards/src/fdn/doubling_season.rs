// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Doubling Season — `{4}{G}` enchantment.
//! "If an effect would create one or more tokens under your control, it creates
//! twice that many of those tokens instead.
//! If an effect would put one or more counters on a permanent you control, it
//! puts twice that many of those counters on that permanent instead."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    CounterKindFilter, ReplacementCondition, ReplacementDuration, ReplacementEffect,
    ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Doubling Season");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_triggered_ability(
        TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: install_doubling_replacements,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        },
    ))
}

fn install_doubling_replacements(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::InstallReplacementEffect {
            effect: Box::new(ReplacementEffect {
                source: trig.source,
                id: 0,
                condition: ReplacementCondition::WouldCreateToken {
                    token_filter: ObjectFilter::default()
                        .controlled_by(ControllerConstraint::You),
                },
                kind: ReplacementKind::MultiplyTokens(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
        },
        Effect::InstallReplacementEffect {
            effect: Box::new(ReplacementEffect {
                source: trig.source,
                id: 0,
                condition: ReplacementCondition::WouldPlaceCounters {
                    object_filter: ObjectFilter::permanent()
                        .controlled_by(ControllerConstraint::You),
                    kinds: CounterKindFilter::Any,
                },
                kind: ReplacementKind::MultiplyCounters(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
        },
    ]
}
