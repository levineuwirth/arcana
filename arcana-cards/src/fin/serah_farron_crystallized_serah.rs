// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Serah Farron // Crystallized Serah — `{1}{G}{W}` Legendary Creature — Human
//! Citizen 2/2.
//!
//! The first legendary creature spell you cast each turn costs {2} less to
//! cast.
//! At the beginning of combat on your turn, if you control two or more other
//! legendary creatures, you may transform Serah Farron.
//!
//! //
//!
//! Legendary Artifact
//! The first legendary creature spell you cast each turn costs {2} less to
//! cast.
//! Legendary creatures you control get +2/+2.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Serah Farron");
    let back_name = reg.interner_mut().intern("Crystallized Serah");

    let mut front_subtypes = SubtypeSet::default();
    let human = reg.interner_mut().intern("Human");
    let citizen = reg.interner_mut().intern("Citizen");
    front_subtypes.0.insert(human);
    front_subtypes.0.insert(citizen);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        subtypes: front_subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::white() | ColorSet::green(),
            types: TypeLine::ARTIFACT.into(),
            supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
            ..Default::default()
        },
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            .with_static(vec![
                // On both faces.
                ContinuousEffect::spell_cost_modifier(
                    NULL_OBJECT_ID,
                    ObjectFilter {
                        custom: Some(|o, s| script::spells_cast_this_turn(s, &legendary_creature(), o.controller) == 0),
                        ..legendary_creature()
                    },
                    ControllerConstraint::You,
                    -2,
                    Duration::WhileSourceOnBattlefield,
                ),
                // Crystallized Serah: "Legendary creatures you control get +2/+2."
                ContinuousEffect::filtered_pump(
                    NULL_OBJECT_ID,
                    legendary_creature().controlled_by(ControllerConstraint::You),
                    2,
                    2,
                    Duration::WhileSourceShowsFace(1),
                ),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::BeginCombat,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(if_you_control_two_other_legends),
                effect: transform_trigger,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
    )
}

fn legendary_creature() -> ObjectFilter {
    ObjectFilter::creature().with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY))
}

/// "if you control two or more other legendary creatures"
fn if_you_control_two_other_legends(s: &GameState, src: ObjectId, you: PlayerId, _: &CardRegistry) -> bool {
    conditions::you_control_others_at_least(s, src, you, &legendary_creature(), 2)
}

fn transform_trigger(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Transform { target: trig.source }),
        otherwise: None,
    }]
}
