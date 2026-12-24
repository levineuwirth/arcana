// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! War Balloon — `{2}{R}` 4/3 artifact — Vehicle.
//! "Flying"
//! "{1}: Put a fire counter on this Vehicle."
//! "As long as this Vehicle has three or more fire counters on it, it's an
//! artifact creature."
//! "Crew 3"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, ContinuousEffectKind, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("War Balloon");
    let vehicle = reg.interner_mut().intern("Vehicle");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vehicle);
    let fire = CounterKind::Named(reg.interner_mut().intern("fire"));
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_add_type(
                NULL_OBJECT_ID,
                ObjectFilter {
                    has_counter: Some(fire),
                    custom: Some(three_or_more_fire_counters),
                    ..ObjectFilter::this_object()
                },
                TypeLine::CREATURE.into(),
                Duration::WhileSourceOnBattlefield,
            )])
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}: Put a fire counter on this Vehicle.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: add_fire_counter,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "Crew 3".into(),
                cost: ActivationCost {
                    crew: Some(3),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: crew,
            }),
    )
}

/// Three or more fire counters on this Vehicle. A filter's function has no
/// registry to look the counter's name up in, so it takes the counter kind
/// from this Vehicle's own static, whose filter names it.
fn three_or_more_fire_counters(vehicle: &GameObject, state: &GameState) -> bool {
    state.continuous_effects.iter().any(|e| {
        e.source == vehicle.id
            && matches!(&e.kind, ContinuousEffectKind::FilteredAddType { filter, .. }
                if filter.only_source
                    && filter.has_counter.as_ref()
                        .is_some_and(|kind| vehicle.count_counters(kind.clone()) >= 3))
    })
}

fn add_fire_counter(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(fire) = reg.interner().lookup("fire") else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: ctx.source,
        kind: CounterKind::Named(fire),
        count: 1,
    }]
}

/// Crew: this Vehicle becomes an artifact creature until end of turn.
fn crew(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddType {
        target: ctx.source,
        types: TypeLine::CREATURE.into(),
        duration: Duration::EndOfTurn,
    }]
}
