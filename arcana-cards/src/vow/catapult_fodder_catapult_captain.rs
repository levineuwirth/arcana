// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Catapult Fodder // Catapult Captain — `{2}{B}` Zombie 1/5.
//! Front face: At the beginning of combat on your turn, if you control three
//!   or more creatures that each have toughness greater than their power,
//!   transform this creature.
//! Back face (Catapult Captain): {2}{B}, {T}, Sacrifice another creature:
//!   Target opponent loses life equal to the sacrificed creature's toughness.
//!
//! The back-face activated ability is wired on the shared CardDefinition and
//! gated to the back face via `face_gate: Some(1)`.
//!
//! Front-face transform condition "three or more creatures where toughness >
//! power" is expressed as an `intervening_if` over
//! `ObjectFilter::creature().with_pt_compare(PtCompare::ToughnessGreater)`.

use arcana_core::{conditions, script};
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardFace, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, PtCompare, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Catapult Fodder");
    let zombie_sub = reg.interner_mut().intern("Zombie");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie_sub);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };

    let back_name = reg.interner_mut().intern("Catapult Captain");
    let back_zombie_sub = reg.interner_mut().intern("Zombie");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(back_zombie_sub);

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::black(),
            types: TypeLine::CREATURE.into(),
            subtypes: back_subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(6)),
            ..Default::default()
        },
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            // Front face: at beginning of combat on your turn, (conditionally) transform.
            // Intervening-if "if you control 3+ creatures where toughness > power"
            // expressed via with_pt_compare(ToughnessGreater).
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::BeginCombat,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(iif_three_toughness_over_power),
                effect: front_combat_transform,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            // Back face: {2}{B}, {T}, Sacrifice another creature: Target opponent loses life.
            // Wired on the shared CardDefinition, gated to the back face (face_gate: Some(1)).
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{B}, {T}, Sacrifice another creature: Target opponent loses life equal to the sacrificed creature's toughness.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{B}").expect("valid cost"),
                    tap: true,
                    sacrifice_other: Some(ObjectFilter::creature().excluding_source()),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_opponent()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: Some(1), // back face only
                effect: back_activated,
            })
    )
}

/// "if you control three or more creatures that each have toughness greater
/// than their power" — power-vs-toughness compare on each creature you control.
fn iif_three_toughness_over_power(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    conditions::you_control_at_least(
        state,
        you,
        &ObjectFilter::creature().with_pt_compare(PtCompare::ToughnessGreater),
        3,
    )
}

fn front_combat_transform(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Transform { target: trig.source }]
}

fn back_activated(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(&paid) = ctx.sacrificed.first() else { return Vec::new() };
    let x = script::toughness_of(state, paid).max(0) as u32;
    let Some(player) = ctx.targets.targets.first().and_then(|t| t.player_id()) else { return Vec::new() };
    vec![Effect::LoseLife { player, amount: x }]
}
