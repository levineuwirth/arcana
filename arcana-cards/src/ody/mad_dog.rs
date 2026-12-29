// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mad Dog — `{1}{R}` Creature — Dog 2/2.
//!
//! At the beginning of your end step, if this creature didn't attack or come
//! under your control this turn, sacrifice it.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mad Dog");
    let dog = reg.interner_mut().intern("Dog");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dog);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(if_it_didnt_attack_or_come_to_you),
                effect: sacrifice_it,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "if this creature didn't attack or come under your control this turn"
fn if_it_didnt_attack_or_come_to_you(s: &GameState, src: ObjectId, _: PlayerId, _: &CardRegistry) -> bool {
    !conditions::source_attacked_this_turn(s, src) && !conditions::source_came_under_your_control_this_turn(s, src)
}

fn sacrifice_it(state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    // Only its controller can sacrifice it.
    if script::target_controller(state, trig.source, PlayerId::MAX) != trig.controller { return Vec::new(); }
    vec![Effect::SacrificePermanent { target: trig.source }]
}
