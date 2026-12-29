// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Intermediate Chirography
//!
//! Enchantment — Class, {1}{B}.
//! (Gain the next level as a sorcery to add its ability.)
//! Level 1 (ETB): When this Class enters, create a 2/1 white and black Inkling creature token
//! with flying.
//! {1}{B}: Level 2
//! Whenever you lose life for the first time each turn, put a +1/+1 counter on target creature
//! you control.
//! {2}{B}: Level 3
//! At the beginning of each end step, if a modified creature died under your control this turn,
//! create a 2/1 white and black Inkling creature token with flying. (Equipment, Auras you
//! control, and counters are modifications.)
//!
//! GAP: the level 3 ability. A creature that has died is not known to have been
//! modified by an Aura its controller controlled.
//! Level 1 ETB token creation is modeled via a triggered ability (ETB).

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationCost, ActivationZone, CardDefinition, CardRegistry,
    EntersWithSpec,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Intermediate Chirography");
    let class_sub = reg.interner_mut().intern("Class");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(class_sub);

    // Pre-intern Inkling subtype for token creation
    let _inkling_sub = reg.interner_mut().intern("Inkling");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::Level,
                count: 1,
            })
            // Level 1 ETB: create a 2/1 white and black Inkling creature token with flying.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_create_inkling,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            // Level 2: "Whenever you lose life for the first time each turn"
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(first_life_lost),
                intervening_if: None,
                effect: on_first_life_lost,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::OncePerTurn,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(ObjectFilter::creature().controlled_by(ControllerConstraint::You)),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            })
            .with_trigger_level(2, 2)
            // Level 2 activation: {1}{B}, requires level >= 1.
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{B}: Level 2.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{B}").expect("valid cost"),
                    class_level: Some(1),
                    ..ActivationCost::default()
                },
                target_requirements: vec![],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: level_up_to_2,
            })
            // Level 3 activation: {2}{B}, requires level >= 2.
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{B}: Level 3.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{B}").expect("valid cost"),
                    class_level: Some(2),
                    ..ActivationCost::default()
                },
                target_requirements: vec![],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: level_up_to_3,
            }),
    )
}

fn make_inkling_token(controller: arcana_core::types::PlayerId, reg: &CardRegistry) -> Effect {
    let inkling = reg.interner().lookup("Inkling").expect("Inkling interned during register()");
    let mut inkling_subtypes = SubtypeSet::default();
    inkling_subtypes.0.insert(inkling);
    Effect::CreateToken {
        controller,
        token: TokenDefinition {
            name: inkling,
            colors: ColorSet::white() | ColorSet::black(),
            types: TypeLine::CREATURE.into(),
            subtypes: inkling_subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![KeywordAbility::Flying],
            abilities: vec![],
        },
    }
}

fn etb_create_inkling(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    vec![make_inkling_token(trig.controller, reg)]
}

fn level_up_to_2(
    _state: &GameState,
    ctx: &arcana_core::registry::ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: ctx.source,
        kind: CounterKind::Level,
        count: 1,
    }]
}

fn level_up_to_3(
    _state: &GameState,
    ctx: &arcana_core::registry::ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: ctx.source,
        kind: CounterKind::Level,
        count: 1,
    }]
}

/// "Whenever you lose life for the first time each turn." The ability
/// triggers once a turn, so what is left to ask is whether you lost life this
/// turn before the Class had it: then the first time has passed.
fn first_life_lost(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else { return false };
    let lost = |e: &GameEvent| matches!(e, GameEvent::LifeLost { player, .. } if *player == you);
    let events = script::this_turn_events(state);
    let since = events.iter().position(|e| matches!(e,
        GameEvent::CounterAdded { object_id, kind: CounterKind::Level, before: 1, .. } if *object_id == source)).unwrap_or(0);
    lost(event) && !events[..since].iter().any(lost)
}

/// "Put a +1/+1 counter on target creature you control."
fn on_first_life_lost(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else { return Vec::new() };
    vec![Effect::AddCounters { target: *id, kind: CounterKind::PlusOnePlusOne, count: 1 }]
}
