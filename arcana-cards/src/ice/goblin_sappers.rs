// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Goblin Sappers — `{1}{R}` 1/1 Goblin with two activated abilities.
//! "{R}{R}, {T}: Target creature you control can't be blocked this turn.
//!  Destroy it and this creature at end of combat."
//! "{R}{R}{R}{R}, {T}: Target creature you control can't be blocked this
//!  turn. Destroy it at end of combat."
//!
//! Each ability makes the target unblockable (`Effect::CantBeBlocked`) and
//! schedules this creature's own delayed ability for the next end of combat
//! about the target: the first destroys it and this creature
//! (`Effect::ScheduleDelayedEffectOn`), the second destroys it
//! (`Effect::DelayedActionOn`, `DelayedAction::Destroy`; CR 603.7e).

use arcana_core::effects::{DelayedAction, DelayedWhen, Effect};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::PendingTrigger;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Goblin Sappers");
    let goblin = reg.interner_mut().intern("Goblin");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(goblin);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{R}{R}, {T}: Target creature you control can't be blocked this turn. Destroy it and this creature at end of combat.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{R}{R}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: unblockable_then_both_destroyed,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{R}{R}{R}{R}, {T}: Target creature you control can't be blocked this turn. Destroy it at end of combat.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{R}{R}{R}{R}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: unblockable_then_destroyed,
            }),
    )
}

/// "Target creature you control can't be blocked this turn. Destroy it and
/// this creature at end of combat."
fn unblockable_then_both_destroyed(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::CantBeBlocked {
            target: *id,
            duration: Duration::EndOfTurn,
        },
        Effect::ScheduleDelayedEffectOn {
            source: ctx.source,
            affected: *id,
            controller: ctx.controller,
            when: DelayedWhen::NextEndOfCombat,
            effect: destroy_both,
        },
    ]
}

/// The delayed ability, at end of combat: "destroy it and this creature".
/// Either one that has left the battlefield since is a new object and is
/// not destroyed (CR 400.7).
fn destroy_both(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    trig.affected
        .into_iter()
        .chain([trig.source])
        .filter(|id| script::still_on_battlefield(state, *id))
        .map(|target| Effect::DestroyPermanent { target })
        .collect()
}

/// "Target creature you control can't be blocked this turn. Destroy it at
/// end of combat."
fn unblockable_then_destroyed(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::CantBeBlocked {
            target: *id,
            duration: Duration::EndOfTurn,
        },
        Effect::DelayedActionOn {
            source: ctx.source,
            affected: *id,
            controller: ctx.controller,
            when: DelayedWhen::NextEndOfCombat,
            action: DelayedAction::Destroy,
        },
    ]
}
