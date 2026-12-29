// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mystifying Maze — nonbasic land (Magic 2011, 2010).
//! "{T}: Add {C}." and "{4}, {T}: Exile target attacking creature an
//! opponent controls. At the beginning of the next end step, return it to
//! the battlefield tapped under its owner's control." An exile, and a delayed
//! ability about the exiled card that returns it tapped.
//! GAP: the target filter cannot require "attacking" (no combat-status
//! predicate in ObjectFilter here) — constrained to a creature an opponent
//! controls.

use arcana_core::effects::{DelayedWhen, Effect};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, ManaColor, TypeLine};
use arcana_core::triggers::PendingTrigger;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mystifying Maze");
    let chars = Characteristics {
        name,
        mana_cost: None,
        colors: ColorSet::new(),
        types: TypeLine::LAND.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add {C}.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_colorless_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}, {T}: Exile target attacking creature an \
                       opponent controls. At the beginning of the next end \
                       step, return it to the battlefield tapped under its \
                       owner's control."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                // GAP: "attacking" is not expressible in this ObjectFilter.
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature()
                            .controlled_by(ControllerConstraint::Opponent),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: exile_and_return,
            }),
    )
}

fn add_colorless_mana(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(ManaColor::Colorless, ctx.source)],
    }]
}

fn exile_and_return(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    // The delayed ability is the Maze's (CR 603.7e), about the card this
    // resolution exiled (CR 400.7j).
    vec![
        Effect::ExilePermanent { target: *id },
        Effect::ScheduleDelayedEffectOn {
            source: ctx.source,
            affected: *id,
            controller: ctx.controller,
            when: DelayedWhen::NextEndStep,
            effect: return_tapped,
        },
    ]
}

/// At the beginning of the next end step: the exiled card returns tapped
/// under its owner's control.
fn return_tapped(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(card) = trig.affected else { return Vec::new(); };
    vec![Effect::ReturnFromExileAs {
        target: card,
        controller: None,
        tapped: true,
        transformed: false,
        counters: Vec::new(),
        becomes: Vec::new(),
    }]
}
