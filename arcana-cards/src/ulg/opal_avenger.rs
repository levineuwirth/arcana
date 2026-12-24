// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Opal Avenger — `{2}{W}` enchantment (Prophecy).
//! "When you have 10 or less life, if this permanent is an
//! enchantment, it becomes a 3/5 Soldier creature."
//!
//! The trigger sets this permanent's card types to creature and its
//! creature types to Soldier (CR 205.1a). It is no enchantment
//! afterwards, so the "if this permanent is an enchantment" check keeps
//! it from waking twice.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Opal Avenger");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_trigger_time_condition(1).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                // GAP: trigger — "When you have 10 or less life" is a
                // state-threshold trigger with no TriggerCondition
                // variant; approximated as an upkeep check gated by an
                // intervening-if on the life total.
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(if_life_ten_or_less),
                effect: become_soldier,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…you have 10 or less life…"
fn if_life_ten_or_less(
    s: &GameState,
    src: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    is_an_enchantment(s, src)
        && conditions::life_at_most(s, you, 10)
}

/// "…it becomes a 3/5 Soldier creature."
fn become_soldier(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // The trigger-time condition above is not checked again on resolution,
    // so "if this permanent is an enchantment" is checked here as well
    // (CR 603.4): a second trigger already on the stack does nothing.
    if !is_an_enchantment(state, trig.source) {
        return Vec::new();
    }
    // Its card types are set to creature and its creature types to
    // Soldier: it is no enchantment afterwards (CR 205.1a).
    let mut kinds = SubtypeSet::default();
    for name in ["Soldier"] {
        if let Some(sym) = reg.interner().lookup(name) { kinds.0.insert(sym); }
    }
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_card_types(
                trig.source, trig.source, TypeLine::CREATURE.into(),
                Duration::WhileSourceOnBattlefield),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_creature_types(
                trig.source, trig.source, kinds,
                Duration::WhileSourceOnBattlefield),
        },
        Effect::SetBasePT {
            target: trig.source,
            power: 3,
            toughness: 5,
            duration: Duration::WhileSourceOnBattlefield,
        },
    ]
}

/// "…if this permanent is an enchantment…"
fn is_an_enchantment(s: &GameState, src: ObjectId) -> bool {
    s.compute_characteristics(src)
        .is_some_and(|c| c.types.0 & TypeLine::ENCHANTMENT != 0)
}
