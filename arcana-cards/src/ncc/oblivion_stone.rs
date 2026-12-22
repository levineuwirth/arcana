// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Oblivion Stone — `{3}` artifact.
//! "{4}, {T}: Put a fate counter on target permanent.
//! {5}, {T}, Sacrifice this artifact: Destroy each nonland permanent without
//! a fate counter on it, then remove all fate counters from all permanents."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Oblivion Stone");
    let _fate = reg.interner_mut().intern("fate");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}, {T}: Put a fate counter on target permanent.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(ObjectFilter::permanent()),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: add_fate_counter,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{5}, {T}, Sacrifice this artifact: Destroy each nonland \
                       permanent without a fate counter on it, then remove all \
                       fate counters from all permanents."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{5}").expect("valid cost"),
                    tap: true,
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: destroy_unfated_and_clear_fate,
            }),
    )
}

fn add_fate_counter(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let Some(fate) = reg.interner().lookup("fate") else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::Named(fate),
        count: 1,
    }]
}

fn destroy_unfated_and_clear_fate(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(fate_sym) = reg.interner().lookup("fate") else {
        return Vec::new();
    };
    let fate_kind = CounterKind::Named(fate_sym);

    let nonlands = script::ids_matching(
        state,
        &ObjectFilter::permanent().without_types(TypeLine::LAND.into()),
        ctx.controller,
    );
    let to_destroy: Vec<ObjectId> = nonlands
        .into_iter()
        .filter(|&id| {
            state
                .objects
                .get(id)
                .is_some_and(|o| o.count_counters(fate_kind) == 0)
        })
        .collect();

    let all_with_fate: Vec<(ObjectId, u32)> = script::ids_matching(
        state,
        &ObjectFilter::permanent(),
        ctx.controller,
    )
    .into_iter()
    .filter_map(|id| {
        let count = state.objects.get(id).map_or(0, |o| o.count_counters(fate_kind));
        (count > 0).then_some((id, count))
    })
    .collect();

    let mut effects = Vec::new();
    if !to_destroy.is_empty() {
        effects.push(Effect::ForEach {
            targets: to_destroy,
            effect: Box::new(Effect::DestroyPermanent {
                target: NULL_OBJECT_ID,
            }),
        });
    }
    for (id, count) in all_with_fate {
        effects.push(Effect::RemoveCounters {
            target: id,
            kind: fate_kind,
            count,
        });
    }
    effects
}
