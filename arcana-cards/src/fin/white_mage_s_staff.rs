// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! White Mage's Staff — `{1}{W}` Artifact — Equipment (FIN).
//! "Job select (When this Equipment enters, create a 1/1 colorless Hero creature token,
//! then attach this to it.)"
//! "Equipped creature gets +1/+1, has \"Whenever this creature attacks, you gain 1 life,\"
//! and is a Cleric in addition to its other types."
//! "Equip {3}"

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
    GRANTED_TRIGGER_ID_BASE,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("White Mage's Staff");
    let equipment = reg.interner_mut().intern("Equipment");
    let _hero = reg.interner_mut().intern("Hero");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let mut cleric_subtypes = SubtypeSet::default();
    cleric_subtypes.0.insert(cleric);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    let attack_gain_life = TriggeredAbilityDef {
        id: GRANTED_TRIGGER_ID_BASE + 1,
        trigger_condition: TriggerCondition::SelfAttacks,
        intervening_if: None,
        effect: gain_one_life,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{3}").expect("valid cost"))
            .with_static(vec![
                ContinuousEffect::attached_pt(
                    NULL_OBJECT_ID,
                    1,
                    1,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_grant_triggered(
                    NULL_OBJECT_ID,
                    attack_gain_life,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_subtypes(
                    NULL_OBJECT_ID,
                    cleric_subtypes,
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
            keywords: Vec::new(),
            abilities: Vec::new(),
        },
        attachment: trig.source,
    }]
}

fn gain_one_life(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::GainLife {
        player: trig.controller,
        amount: 1,
    }]
}
