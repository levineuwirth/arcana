// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thunderous Velocipede — `{1}{G}{G}` 5/5 Artifact — Vehicle.
//! "Trample"
//! "Each other Vehicle and creature you control enters with an additional +1/+1
//! counter on it if its mana value is 4 or less. Otherwise, it enters with
//! three additional +1/+1 counters on it."
//! "Crew 3"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thunderous Velocipede");
    let vehicle = reg.interner_mut().intern("Vehicle");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vehicle);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    // Partition "Vehicle and creature you control" into two disjoint classes
    // (creatures; and noncreature artifact Vehicles) across the MV <= 4 vs
    // MV >= 5 boundary so a permanent that is both a creature and a Vehicle
    // is never double-counted. Printed replacements install after this
    // permanent's own entry (CR 614.12), so it never modifies its own entry.
    let creature_le_4 = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .with_max_cmc(4);
    let noncreature_vehicle_le_4 = ObjectFilter::permanent()
        .with_types(TypeLine::ARTIFACT.into())
        .without_types(TypeLine::CREATURE.into())
        .with_subtype_sym(vehicle)
        .controlled_by(ControllerConstraint::You)
        .with_max_cmc(4);
    let creature_ge_5 = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .with_min_cmc(5);
    let noncreature_vehicle_ge_5 = ObjectFilter::permanent()
        .with_types(TypeLine::ARTIFACT.into())
        .without_types(TypeLine::CREATURE.into())
        .with_subtype_sym(vehicle)
        .controlled_by(ControllerConstraint::You)
        .with_min_cmc(5);

    let etb_counters = |object_filter: ObjectFilter, count: u32| ReplacementEffect {
        source: NULL_OBJECT_ID,
        id: 0,
        condition: ReplacementCondition::WouldEnterBattlefield { object_filter },
        kind: ReplacementKind::EtbWithCounters {
            kind: CounterKind::PlusOnePlusOne,
            count,
        },
        is_self_replacement: false,
        duration: ReplacementDuration::WhileSourceOnBattlefield,
        state_gate: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_replacements(vec![
                etb_counters(creature_le_4, 1),
                etb_counters(noncreature_vehicle_le_4, 1),
                etb_counters(creature_ge_5, 3),
                etb_counters(noncreature_vehicle_ge_5, 3),
            ])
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

fn crew(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddType {
        target: ctx.source,
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        duration: Duration::EndOfTurn,
    }]
}
