// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Blinkmoth Urn — `{5}` artifact (Mirrodin, 2003).
//! "At the beginning of each player's first main phase, if this
//! artifact is untapped, that player adds {C} for each artifact they
//! control." Modeled as two triggers (one for your precombat main,
//! one for each opponent's) so "that player" is identified in the
//! two-player engine.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, ColorSet, ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Blinkmoth Urn");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::PhaseBegins {
                    phase: Phase::PreCombatMain,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(if_untapped),
                effect: your_main_mana,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::PhaseBegins {
                    phase: Phase::PreCombatMain,
                    whose: ControllerConstraint::Opponent,
                },
                intervening_if: Some(if_untapped),
                effect: opponent_main_mana,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "if this artifact is untapped"
fn if_untapped(s: &GameState, src: ObjectId, _: PlayerId, _: &CardRegistry) -> bool {
    conditions::source_is_untapped(s, src)
}

fn your_main_mana(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::new()
        .with_types(TypeLine::ARTIFACT.into())
        .controlled_by(ControllerConstraint::You);
    let n = script::count_matching(state, &filter, trig.controller);
    vec![Effect::AddMana {
        player: trig.controller,
        mana: (0..n)
            .map(|_| ManaUnit::plain(ManaColor::Colorless, trig.source))
            .collect(),
    }]
}

fn opponent_main_mana(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(&opp) = script::opponents(state, trig.controller).first() else {
        return Vec::new();
    };
    let filter = ObjectFilter::new()
        .with_types(TypeLine::ARTIFACT.into())
        .controlled_by(ControllerConstraint::You);
    let n = script::count_matching(state, &filter, opp);
    vec![Effect::AddMana {
        player: opp,
        mana: (0..n)
            .map(|_| ManaUnit::plain(ManaColor::Colorless, trig.source))
            .collect(),
    }]
}
