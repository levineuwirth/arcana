// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rasputin Dreamweaver — `{4}{W}{U}` Legendary Creature — Human Wizard 4/1.
//!
//! Rasputin enters with seven dream counters on it.
//! Remove a dream counter from Rasputin: Add {C}.
//! Remove a dream counter from Rasputin: Prevent the next 1 damage that would
//! be dealt to Rasputin this turn.
//! At the beginning of your upkeep, if Rasputin started the turn untapped, put
//! a dream counter on it.
//! Rasputin can't have more than seven dream counters on it.
//!
//! GAP: "Rasputin can't have more than seven dream counters on it": no replacement
//! or static limits how many counters a permanent has. The upkeep ability stops at
//! seven; an effect that adds more, such as proliferate, is not stopped.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry, EntersWithSpec,
};
use arcana_core::replacement::ReplacementDuration;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::turn::Step;
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, SupertypeSet,
    TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rasputin Dreamweaver");
    let human = reg.interner_mut().intern("Human");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(wizard);

    let dream_counter = CounterKind::Named(
        reg.interner_mut().intern("dream"),
    );

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{W}{U}").expect("valid cost")),
        colors: ColorSet::white() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    let enters_with = CounterKind::Named(reg.interner_mut().intern("dream"));
    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters { kind: enters_with, count: 7 })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(if_it_started_untapped),
                effect: upkeep_add_dream,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "Remove a dream counter from Rasputin: Add {C}.".into(),
                cost: ActivationCost {
                    remove_self_counter: Some((dream_counter, 1)),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_colorless,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "Remove a dream counter from Rasputin: Prevent the next 1 damage that would be dealt to Rasputin this turn.".into(),
                cost: ActivationCost {
                    remove_self_counter: Some((dream_counter, 1)),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: prevent_one,
            }),
    )
}

/// "if Rasputin started the turn untapped"
fn if_it_started_untapped(s: &GameState, src: ObjectId, _: PlayerId, _: &CardRegistry) -> bool {
    script::started_the_turn_untapped(s, src)
}

fn upkeep_add_dream(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let Some(kind) = reg.interner().lookup("dream").map(CounterKind::Named) else { return Vec::new(); };
    if conditions::source_counters_at_least(state, trig.source, kind, 7) { return Vec::new(); }
    vec![Effect::AddCounters { target: trig.source, kind, count: 1 }]
}

fn add_colorless(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(ManaColor::Colorless, ctx.source)],
    }]
}

fn prevent_one(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::PreventDamage {
        target: DamageTarget::Object(ctx.source),
        amount: Some(1),
        duration: ReplacementDuration::EndOfTurn,
    }]
}
