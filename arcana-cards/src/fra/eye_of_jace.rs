// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Eye of Jace — `{1}` Artifact.
//! "At the beginning of your upkeep, surveil 1. Then if there are seven
//! or more cards in your graveyard, sacrifice this artifact, it deals 2
//! damage to each opponent, and you gain 2 life."

use arcana_core::effects::{Condition, Effect};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{CmcCondition, ControllerConstraint};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Eye of Jace");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::Upkeep,
                whose: ControllerConstraint::You,
            },
            intervening_if: None,
            effect: upkeep_surveil_and_threshold,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn upkeep_surveil_and_threshold(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut then_effects = vec![Effect::SacrificePermanent {
        target: trig.source,
    }];
    for opp in script::opponents(state, trig.controller) {
        then_effects.push(Effect::DealDamage {
            source: trig.source,
            target: DamageTarget::Player(opp),
            amount: 2,
        });
    }
    then_effects.push(Effect::GainLife {
        player: trig.controller,
        amount: 2,
    });
    vec![
        Effect::Surveil {
            player: trig.controller,
            count: 1,
        },
        Effect::Conditional {
            condition: Condition::GraveyardCount(trig.controller, CmcCondition::Ge(7)),
            then: Box::new(Effect::Sequence(then_effects)),
            otherwise: None,
        },
    ]
}
