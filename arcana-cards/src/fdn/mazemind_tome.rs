// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mazemind Tome — `{2}` artifact — Book (Foundations).
//! "{T}, Put a page counter on this artifact: Scry 1."
//! "{2}, {T}, Put a page counter on this artifact: Draw a card."
//! "When there are four or more page counters on this artifact, exile it.
//! If you do, you gain 4 life."

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerSelf, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PlayerId, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mazemind Tome");
    let book = reg.interner_mut().intern("Book");
    let page = reg.interner_mut().intern("page");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(book);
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
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Put a page counter on this artifact: Scry 1.".into(),
                cost: ActivationCost {
                    tap: true,
                    add_self_counter: Some((CounterKind::Named(page), 1)),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: scry_one,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}, {T}, Put a page counter on this artifact: Draw a card.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}").expect("valid cost"),
                    tap: true,
                    add_self_counter: Some((CounterKind::Named(page), 1)),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: draw_one,
            })
            .with_trigger_time_condition(1)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::CounterAdded {
                    on: TriggerSelf::Source,
                    kind: Some(CounterKind::Named(page)),
                    chapter: None,
                },
                intervening_if: Some(if_four_or_more_page_counters),
                effect: exile_and_gain_life,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn scry_one(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Scry { player: ctx.controller, count: 1 }]
}

fn draw_one(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards { player: ctx.controller, count: 1 }]
}

fn if_four_or_more_page_counters(
    state: &GameState,
    source: ObjectId,
    _you: PlayerId,
    reg: &CardRegistry,
) -> bool {
    let Some(page) = reg.interner().lookup("page") else {
        return false;
    };
    conditions::source_counters_at_least(state, source, CounterKind::Named(page), 4)
}

fn exile_and_gain_life(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // "Exile it. If you do, you gain 4 life." — do not gain life if Mazemind
    // Tome already left the battlefield before this trigger resolved.
    if !state
        .objects
        .get(trig.source)
        .is_some_and(|o| o.zone.is_battlefield())
    {
        return Vec::new();
    }
    vec![
        Effect::ExilePermanent { target: trig.source },
        Effect::GainLife { player: trig.controller, amount: 4 },
    ]
}
