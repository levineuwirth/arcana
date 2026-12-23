// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Astrologian's Planisphere — `{1}{U}` blue Artifact — Equipment.
//! Job select (When this Equipment enters, create a 1/1 colorless Hero creature
//! token, then attach this to it.)
//! Equipped creature is a Wizard in addition to its other types and has
//! "Whenever you cast a noncreature spell and whenever you draw your third card
//! each turn, put a +1/+1 counter on this creature."
//! Diana — Equip {2}.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    GRANTED_TRIGGER_ID_BASE, PendingTrigger, TriggerCondition, TriggerFrequency,
    TriggeredAbilityDef, your_nth_draw,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Astrologian's Planisphere");
    let equipment = reg.interner_mut().intern("Equipment");
    let _ = reg.interner_mut().intern("Hero");
    let wizard_subs = SubtypeSet::from_names(reg.interner_mut(), ["Wizard"]);
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{2}").expect("valid cost"))
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: job_select,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_static(vec![
                ContinuousEffect::attached_subtypes(
                    NULL_OBJECT_ID,
                    wizard_subs,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_grant_triggered(
                    NULL_OBJECT_ID,
                    TriggeredAbilityDef {
                        id: GRANTED_TRIGGER_ID_BASE + 1,
                        trigger_condition: TriggerCondition::SpellCast {
                            filter: Some(
                                ObjectFilter::new().without_types(TypeLine::CREATURE.into()),
                            ),
                            caster: ControllerConstraint::You,
                        },
                        intervening_if: None,
                        effect: add_plus_one_counter,
                        trigger_zones: vec![Zone::Battlefield],
                        frequency: TriggerFrequency::EachTime,
                        target_requirements: Vec::new(),
                    },
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_grant_triggered(
                    NULL_OBJECT_ID,
                    TriggeredAbilityDef {
                        id: GRANTED_TRIGGER_ID_BASE + 2,
                        trigger_condition: TriggerCondition::Custom(your_nth_draw::<3>),
                        intervening_if: None,
                        effect: add_plus_one_counter,
                        trigger_zones: vec![Zone::Battlefield],
                        frequency: TriggerFrequency::EachTime,
                        target_requirements: Vec::new(),
                    },
                    Duration::WhileSourceOnBattlefield,
                ),
            ]),
    )
}

fn job_select(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(hero) = reg.interner().lookup("Hero") else {
        return Vec::new();
    };
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(hero);
    vec![Effect::CreateTokenAndAttach {
        controller: trig.controller,
        token: TokenDefinition {
            name: hero,
            colors: ColorSet::new(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: Vec::new(),
            abilities: Vec::new(),
        },
        attachment: trig.source,
    }]
}

fn add_plus_one_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: trig.source,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
