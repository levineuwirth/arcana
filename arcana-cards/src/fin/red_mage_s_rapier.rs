// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Red Mage's Rapier — `{1}{R}` Artifact — Equipment.
//! "Job select (When this Equipment enters, create a 1/1 colorless Hero
//! creature token, then attach this to it.)
//! Equipped creature has 'Whenever you cast a noncreature spell, this creature
//! gets +2/+0 until end of turn' and is a Wizard in addition to its other types.
//! Equip `{3}`."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
    GRANTED_TRIGGER_ID_BASE,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Red Mage's Rapier");
    let equipment = reg.interner_mut().intern("Equipment");
    let _hero = reg.interner_mut().intern("Hero");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let mut wizard_subtypes = SubtypeSet::default();
    wizard_subtypes.0.insert(wizard);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    let granted_trigger = TriggeredAbilityDef {
        id: GRANTED_TRIGGER_ID_BASE + 1,
        trigger_condition: TriggerCondition::SpellCast {
            filter: Some(
                ObjectFilter::new().without_types(TypeLine::CREATURE.into()),
            ),
            caster: ControllerConstraint::You,
        },
        intervening_if: None,
        effect: pump_on_noncreature,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{3}").expect("valid cost"))
            .with_static(vec![
                ContinuousEffect::attached_grant_triggered(
                    NULL_OBJECT_ID,
                    granted_trigger,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_subtypes(
                    NULL_OBJECT_ID,
                    wizard_subtypes,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: job_select,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn pump_on_noncreature(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Pump {
        target: trig.source,
        power: 2,
        toughness: 0,
        duration: Duration::EndOfTurn,
        keywords: vec![],
    }]
}

fn job_select(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let hero = reg.interner().lookup("Hero").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(hero);
    vec![Effect::CreateTokenAndAttach {
        controller: trig.controller,
        token: TokenDefinition {
            name: hero,
            colors: ColorSet::colorless(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        },
        attachment: trig.source,
    }]
}
