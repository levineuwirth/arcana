// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Lurking Jackals — `{B}` enchantment.
//! "When an opponent has 10 or less life, if this permanent is an
//! enchantment, it becomes a 3/2 Jackal creature."
//!
//! The trigger sets this permanent's card types to creature and its
//! creature types to Jackal (CR 205.1a). It is no enchantment
//! afterwards, so the "if this permanent is an enchantment" check keeps
//! it from waking twice. GAP: "when an opponent has 10 or less life" is
//! a state trigger; it is checked at each upkeep instead.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Lurking Jackals");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_trigger_time_condition(1).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                // GAP: state trigger "when an opponent has 10 or less
                // life" — no state-trigger condition exists; checked at
                // each upkeep instead.
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: Some(if_opponent_at_ten_or_less),
                effect: become_jackal,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…an opponent has 10 or less life…"
fn if_opponent_at_ten_or_less(
    s: &GameState,
    src: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    is_an_enchantment(s, src)
        && script::opponents(s, you)
        .iter()
        .any(|&p| conditions::life_at_most(s, p, 10))
}

/// "…it becomes a 3/2 Jackal creature."
fn become_jackal(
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
    // Jackal: it is no enchantment afterwards (CR 205.1a).
    let mut kinds = SubtypeSet::default();
    for name in ["Jackal"] {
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
            toughness: 2,
            duration: Duration::WhileSourceOnBattlefield,
        },
    ]
}

/// "…if this permanent is an enchantment…"
fn is_an_enchantment(s: &GameState, src: ObjectId) -> bool {
    s.compute_characteristics(src)
        .is_some_and(|c| c.types.0 & TypeLine::ENCHANTMENT != 0)
}
