// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Warrior's Sword — `{3}{R}` Artifact — Equipment (FIN).
//! "Job select (When this Equipment enters, create a 1/1 colorless Hero creature token,
//! then attach this to it.)"
//! "Equipped creature gets +3/+2 and is a Warrior in addition to its other types."
//! "Equip {5}"

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Warrior's Sword");
    let equipment = reg.interner_mut().intern("Equipment");
    let _hero = reg.interner_mut().intern("Hero");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let mut warrior_subtypes = SubtypeSet::default();
    warrior_subtypes.0.insert(warrior);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{5}").expect("valid cost"))
            .with_static(vec![
                ContinuousEffect::attached_pt(
                    NULL_OBJECT_ID,
                    3,
                    2,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_subtypes(
                    NULL_OBJECT_ID,
                    warrior_subtypes,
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
