// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Emergency Holographic Crew — `{3}{U}` 3/4 Artifact Creature — Illusion Officer.
//! When this creature enters, choose one —
//! • Return target Spacecraft card from your graveyard to your hand.
//! • Surveil 2.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Emergency Holographic Crew");
    let illusion = reg.interner_mut().intern("Illusion");
    let officer = reg.interner_mut().intern("Officer");
    let spacecraft = reg.interner_mut().intern("Spacecraft");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(illusion);
    subtypes.0.insert(officer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: unused_modal_fallback,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Return target Spacecraft card from your graveyard to your hand.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Card {
                                zone: Zone::Graveyard(0),
                                filter: ObjectFilter::new()
                                    .with_types(TypeLine::ARTIFACT.into())
                                    .with_subtype_sym(spacecraft)
                                    .controlled_by(ControllerConstraint::You),
                            },
                            count: TargetCount::Exactly(1),
                            controller: None,
                        }],
                        effect: mode_return_spacecraft,
                    },
                    TriggerMode {
                        description: "Surveil 2.".into(),
                        target_requirements: Vec::new(),
                        effect: mode_surveil_two,
                    },
                ],
            ),
    )
}

fn unused_modal_fallback(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn mode_return_spacecraft(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ReturnFromGraveyardToHand { target: *id }]
}

fn mode_surveil_two(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Surveil {
        player: trig.controller,
        count: 2,
    }]
}
