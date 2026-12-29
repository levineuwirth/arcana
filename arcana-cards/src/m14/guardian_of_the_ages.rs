// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Guardian of the Ages — `{7}` Artifact Creature — Golem 7/7.
//!
//! Defender
//! When a creature attacks you or a planeswalker you control, if this creature
//! has defender, it loses defender and gains trample.

use arcana_core::combat::DefendingEntity;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Guardian of the Ages");
    let golem = reg.interner_mut().intern("Golem");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(golem);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{7}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(7)),
        toughness: Some(PtValue::Fixed(7)),
        keywords: vec![KeywordAbility::Defender],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(a_creature_attacks_you),
                intervening_if: Some(if_it_has_defender),
                effect: lose_defender_gain_trample,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "if this creature has defender"
fn if_it_has_defender(s: &GameState, src: ObjectId, you: PlayerId, _: &CardRegistry) -> bool {
    script::was(s, src, &ObjectFilter::creature().with_keyword(KeywordAbility::Defender), you)
}

/// "When a creature attacks you or a planeswalker you control".
fn a_creature_attacks_you(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    let GameEvent::CreatureAttacks { defending, .. } = event else { return false };
    let you = s.object_or_lki(src).map_or(PlayerId::MAX, |o| o.controller);
    match defending {
        DefendingEntity::Player(p) => *p == you,
        DefendingEntity::Planeswalker(id) => script::target_controller(s, *id, 0) == you,
        _ => false,
    }
}

fn lose_defender_gain_trample(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::remove_keyword(
                trig.source, trig.source, KeywordAbility::Defender, Duration::Permanent),
        },
        Effect::GrantKeyword {
            target: trig.source,
            keyword: KeywordAbility::Trample,
            duration: Duration::Permanent,
        },
    ]
}
