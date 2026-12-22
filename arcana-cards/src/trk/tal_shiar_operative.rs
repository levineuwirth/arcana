// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tal Shiar Operative — `{1}{B}` 2/2 Romulan Officer Spy.
//! "Whenever this creature attacks, choose one —
//! • Target creature you control gains deathtouch until end of turn.
//! • Surveil 1."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tal Shiar Operative");
    let romulan = reg.interner_mut().intern("Romulan");
    let officer = reg.interner_mut().intern("Officer");
    let spy = reg.interner_mut().intern("Spy");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(romulan);
    subtypes.0.insert(officer);
    subtypes.0.insert(spy);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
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
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: modal_fallback,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description:
                            "Target creature you control gains deathtouch until end of turn."
                                .into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::creature()
                                    .controlled_by(ControllerConstraint::You),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        }],
                        effect: mode_deathtouch,
                    },
                    TriggerMode {
                        description: "Surveil 1.".into(),
                        target_requirements: Vec::new(),
                        effect: mode_surveil,
                    },
                ],
            ),
    )
}

fn modal_fallback(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn mode_deathtouch(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::GrantKeyword {
        target: *id,
        keyword: KeywordAbility::Deathtouch,
        duration: Duration::EndOfTurn,
    }]
}

fn mode_surveil(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Surveil {
        player: trig.controller,
        count: 1,
    }]
}
