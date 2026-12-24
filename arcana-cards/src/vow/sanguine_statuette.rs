// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sanguine Statuette — `{1}{R}` Artifact.
//! "When this artifact enters, create a Blood token.
//! Whenever you sacrifice a Blood token, you may have this artifact become a 3/3 Vampire artifact creature with haste until end of turn."
//!
//! Note: animation uses `AddType`, which adds, and `set_creature_types`,
//! which replaces the creature types (CR 205.1a); on an unmodified Statuette
//! the resulting type line is exact `Artifact Creature — Vampire`.

use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sanguine Statuette");
    let _vampire = reg.interner_mut().intern("Vampire");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: on_etb,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Sacrificed {
                    filter: ObjectFilter::permanent()
                        .commodity_kind(CommodityToken::Blood)
                        .tokens_only()
                        .controlled_by(ControllerConstraint::You),
                },
                intervening_if: None,
                effect: on_sac_blood,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            }),
    )
}

fn on_etb(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::CreateCommodityToken {
        controller: trig.controller,
        kind: CommodityToken::Blood,
        count: 1,
    }]
}

fn on_sac_blood(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let vampire = reg.interner().lookup("Vampire").unwrap_or_default();
    let mut subtypes = SubtypeSet::new();
    subtypes.insert(vampire);
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::AddType {
                target: trig.source,
                types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
                duration: Duration::EndOfTurn,
            },
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::set_creature_types(
                    trig.source,
                    trig.source,
                    subtypes,
                    Duration::EndOfTurn,
                ),
            },
            Effect::SetBasePT {
                target: trig.source,
                power: 3,
                toughness: 3,
                duration: Duration::EndOfTurn,
            },
            Effect::GrantKeyword {
                target: trig.source,
                keyword: KeywordAbility::Haste,
                duration: Duration::EndOfTurn,
            },
        ])),
        otherwise: None,
    }]
}
