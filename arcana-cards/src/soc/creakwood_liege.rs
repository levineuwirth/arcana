// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Creakwood Liege — `{1}{B/G}{B/G}{B/G}` 2/2 Horror.
//! "Other black creatures you control get +1/+1."
//! "Other green creatures you control get +1/+1."
//! "At the beginning of your upkeep, you may create a 1/1 black and green
//! Worm creature token."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Creakwood Liege");
    let horror = reg.interner_mut().intern("Horror");
    // Pre-intern the token subtype so the resolver can look it up.
    let _worm = reg.interner_mut().intern("Worm");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horror);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B/G}{B/G}{B/G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![],
        ..Default::default()
    };
    // "Other black creatures you control get +1/+1."
    let other_black = ObjectFilter::creature()
        .with_colors(ColorSet::black())
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    // "Other green creatures you control get +1/+1."
    let other_green = ObjectFilter::creature()
        .with_colors(ColorSet::green())
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_black,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_green,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: make_worm,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn make_worm(_state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let worm = reg.interner().lookup("Worm").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(worm);
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::CreateToken {
            controller: trig.controller,
            token: TokenDefinition {
                name: worm,
                colors: ColorSet::black() | ColorSet::green(),
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(PtValue::Fixed(1)),
                toughness: Some(PtValue::Fixed(1)),
                keywords: vec![],
                abilities: vec![],
            },
        }),
        otherwise: None,
    }]
}
