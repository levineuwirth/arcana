// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Yuna, Hope of Spira — `{3}{G}{W}` 3/5 Legendary Creature — Human Cleric.
//!
//! Oracle:
//! * During your turn, Yuna and enchantment creatures you control have
//!   trample, lifelink, and ward {2}.
//! * At the beginning of your end step, return up to one target enchantment
//!   card from your graveyard to the battlefield with a finality counter on
//!   it. (Wired as an end-step targeted trigger.)

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Yuna, Hope of Spira");
    let human = reg.interner_mut().intern("Human");
    let cleric = reg.interner_mut().intern("Cleric");
    // Pre-intern the named "finality" counter for the resolver lookup.
    let _ = reg.interner_mut().intern("finality");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(cleric);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };

    let ward = ManaCost::parse("{2}").expect("valid cost");
    reg.register(
        CardDefinition::new(name, chars).with_static(vec![
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::Always,
                SelfModification::GrantKeyword(KeywordAbility::Trample),
                Duration::WhileControllerTurn,
            ),
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::Always,
                SelfModification::GrantKeyword(KeywordAbility::Lifelink),
                Duration::WhileControllerTurn,
            ),
            ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::Always,
                SelfModification::GrantKeyword(KeywordAbility::Ward(ward.clone())),
                Duration::WhileControllerTurn,
            ),
        ]).with_static(vec![
            ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                ObjectFilter::creature().with_types(TypeLine(TypeLine::CREATURE | TypeLine::ENCHANTMENT)).controlled_by(ControllerConstraint::You).excluding_source(),
                KeywordAbility::Trample,
                Duration::WhileControllerTurn,
            ),
            ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                ObjectFilter::creature().with_types(TypeLine(TypeLine::CREATURE | TypeLine::ENCHANTMENT)).controlled_by(ControllerConstraint::You).excluding_source(),
                KeywordAbility::Lifelink,
                Duration::WhileControllerTurn,
            ),
            ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                ObjectFilter::creature().with_types(TypeLine(TypeLine::CREATURE | TypeLine::ENCHANTMENT)).controlled_by(ControllerConstraint::You).excluding_source(),
                KeywordAbility::Ward(ward),
                Duration::WhileControllerTurn,
            ),
        ]).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::End,
                whose: ControllerConstraint::You,
            },
            intervening_if: None,
            effect: reanimate_enchantment,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Card {
                    zone: Zone::Graveyard(0),
                    filter: ObjectFilter::new()
                        .with_types(TypeLine::ENCHANTMENT.into())
                        .controlled_by(ControllerConstraint::You),
                },
                count: TargetCount::UpTo(1),
                controller: None,
            }],
        }),
    )
}

fn reanimate_enchantment(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let TargetChoice::Object(id) = target else {
        return Vec::new();
    };
    let finality = reg
        .interner()
        .lookup("finality")
        .map(CounterKind::Named)
        .unwrap_or(CounterKind::PlusOnePlusOne);
    vec![
        Effect::ReturnFromGraveyardAs {
            target: *id,
            controller: None,
            tapped: false,
            transformed: false,
            counters: vec![(finality, 1)],
            becomes: Vec::new(),
        },
    ]
}
