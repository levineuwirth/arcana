// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Boros Battleshaper — `{5}{R}{W}` 5/5 red/white Minotaur Soldier.
//! "At the beginning of each combat, up to one target creature attacks or blocks this combat
//! if able and up to one target creature can't attack or block this combat."
//! The first target has to attack this turn if able (`must_attack`); GAP: "blocks
//! this combat if able" has no effect to install. The second can't attack or block.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Boros Battleshaper");
    let minotaur = reg.interner_mut().intern("Minotaur");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(minotaur);
    subtypes.0.insert(soldier);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::PhaseBegins {
                    phase: Phase::Combat,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: None,
                effect: combat_effect,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![
                    TargetRequirement {
                        filter: TargetFilter::Creature,
                        count: TargetCount::UpTo(1),
                        controller: None,
                    },
                    TargetRequirement {
                        filter: TargetFilter::Creature,
                        count: TargetCount::UpTo(1),
                        controller: None,
                    },
                ],
            }),
    )
}

fn combat_effect(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "blocks this combat if able" — no effect makes a creature block
    // if able without naming the attacker; only the attack half is here, and
    // for the turn where the card says this combat.
    // Each clause is "up to one", so either may be empty.
    let targets = &trig.targets.targets;
    let lens = &trig.targets.clause_lengths;
    let split = if lens.len() == 2 { lens[0] as usize } else { 1 };
    let (first, second) = targets.split_at(split.min(targets.len()));
    let mut effects = Vec::new();
    for target in first {
        if let TargetChoice::Object(id) = target {
            effects.push(Effect::InstallContinuousEffect {
                effect: ContinuousEffect::must_attack(trig.source, *id, Duration::EndOfTurn),
            });
        }
    }
    for target in second {
        if let TargetChoice::Object(id) = target {
            effects.push(Effect::ForbidAttacking { target: *id, duration: Duration::EndOfTurn });
            effects.push(Effect::ForbidBlocking { target: *id, duration: Duration::EndOfTurn });
        }
    }
    effects
}
