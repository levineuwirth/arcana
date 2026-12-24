// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Stalactite Dagger — `{2}` artifact — Equipment.
//! "When this Equipment enters, create a 1/1 colorless Shapeshifter creature
//! token with changeling. (It's every creature type.)
//! Equipped creature gets +1/+1 and is all creature types.
//! Equip {2}"

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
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
    let name = reg.interner_mut().intern("Stalactite Dagger");
    // The token's name and creature type, looked up as the trigger resolves.
    let _ = reg.interner_mut().intern("Shapeshifter");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: create_shapeshifter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_static(vec![
                ContinuousEffect::attached_every_creature_type(
                    NULL_OBJECT_ID,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_pt(
                    NULL_OBJECT_ID,
                    1,
                    1,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_equip(ManaCost::parse("{2}").expect("valid cost")),
    )
}

fn create_shapeshifter(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let shapeshifter = reg.interner().lookup("Shapeshifter").expect("interned at registration");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shapeshifter);
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: shapeshifter,
            colors: ColorSet::new(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![KeywordAbility::Changeling],
            abilities: vec![],
        },
    }]
}
