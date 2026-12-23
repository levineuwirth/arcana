// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Samurai's Katana — `{2}{R}` Artifact — Equipment.
//! Job select (When this Equipment enters, create a 1/1 colorless Hero
//! creature token, then attach this to it.)
//! Equipped creature gets +2/+2, has trample and haste, and is a Samurai in
//! addition to its other types.
//! Murasame — Equip `{5}`.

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
    let name = reg.interner_mut().intern("Samurai's Katana");
    let equipment = reg.interner_mut().intern("Equipment");
    let _hero = reg.interner_mut().intern("Hero");
    let samurai_subtypes = SubtypeSet::from_names(reg.interner_mut(), ["Samurai"]);

    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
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
                    2,
                    2,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_keyword(
                    NULL_OBJECT_ID,
                    KeywordAbility::Trample,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_keyword(
                    NULL_OBJECT_ID,
                    KeywordAbility::Haste,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_subtypes(
                    NULL_OBJECT_ID,
                    samurai_subtypes,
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
    let hero = reg
        .interner()
        .lookup("Hero")
        .expect("Hero interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(hero);

    let token = TokenDefinition {
        name: hero,
        colors: ColorSet::colorless(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![],
    };

    vec![Effect::CreateTokenAndAttach {
        controller: trig.controller,
        token,
        attachment: trig.source,
    }]
}
