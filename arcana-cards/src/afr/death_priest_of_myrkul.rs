// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Death-Priest of Myrkul — `{2}{B}{B}` Creature — Tiefling Cleric 2/2.
//!
//! Skeletons, Vampires, and Zombies you control get +1/+1.
//! At the beginning of your end step, if a creature died this turn, you may pay
//! {1}. If you do, create a 1/1 black Skeleton creature token.

use arcana_core::actions::OptionalPaymentKind;
use arcana_core::conditions;
use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Death-Priest of Myrkul");
    let zombie = reg.interner_mut().intern("Zombie");
    let vampire = reg.interner_mut().intern("Vampire");
    let skeleton = reg.interner_mut().intern("Skeleton");
    let tiefling = reg.interner_mut().intern("Tiefling");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(tiefling);
    subtypes.0.insert(cleric);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                ObjectFilter::creature()
                    .with_subtypes_any(vec![skeleton, vampire, zombie])
                    .controlled_by(ControllerConstraint::You),
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(if_a_creature_died),
                effect: end_step_pay_make_skeleton,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "if a creature died this turn"
fn if_a_creature_died(s: &GameState, _: ObjectId, _: PlayerId, _: &CardRegistry) -> bool {
    conditions::a_creature_died_this_turn(s)
}

fn end_step_pay_make_skeleton(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let skeleton = reg.interner().lookup("Skeleton").unwrap_or_default();
    let mut sub = SubtypeSet::default();
    sub.0.insert(skeleton);
    vec![Effect::OptionalPayment {
        chooser: trig.controller,
        cost: OptionalPaymentKind::Mana(ManaCost::parse("{1}").expect("valid cost")),
        then: Box::new(Effect::CreateToken {
            controller: trig.controller,
            token: TokenDefinition {
                name: skeleton,
                colors: ColorSet::black(),
                types: TypeLine::CREATURE.into(),
                subtypes: sub,
                power: Some(PtValue::Fixed(1)),
                toughness: Some(PtValue::Fixed(1)),
                keywords: vec![],
                abilities: vec![],
            },
        }),
        else_effect: None,
    }]
}
