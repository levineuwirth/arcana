// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Recumbent Bliss — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block. At the
//!  beginning of your upkeep, you may gain 1 life."
//!
//! Restriction Aura (Pacifism pattern): a printed static of
//! attached_cant_attack + attached_cant_block on the host. Plus a fixed
//! your-upkeep trigger that gains the Aura's controller 1 life (the optional
//! "may" is a beneficial life gain, taken unconditionally).

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Recumbent Bliss");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't attack or block."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: on_upkeep_gain,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_upkeep_gain(_state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife {
        player: trig.controller,
        amount: 1,
    }]
}
