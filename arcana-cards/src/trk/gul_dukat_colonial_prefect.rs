// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gul Dukat, Colonial Prefect — `{4}{B}{B}{B}` 6/6 Legendary Cardassian Rogue
//! with Menace.
//! "At the beginning of each end step, each opponent loses life equal to the
//! life that player lost this turn. You gain life equal to the life lost this
//! way."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gul Dukat, Colonial Prefect");
    let cardassian = reg.interner_mut().intern("Cardassian");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(cardassian);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(6)),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::End,
                whose: ControllerConstraint::Any,
            },
            intervening_if: None,
            effect: end_step_drain_lost_life,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn end_step_drain_lost_life(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    let mut total_lost = 0u32;
    for opp in script::opponents(state, trig.controller)
        .into_iter()
        .filter(|&opp| state.player(opp).is_alive())
    {
        let lost = script::life_lost_this_turn(state, opp);
        if lost > 0 {
            effects.push(Effect::LoseLife {
                player: opp,
                amount: lost,
            });
            total_lost = total_lost.saturating_add(lost);
        }
    }
    if total_lost > 0 {
        effects.push(Effect::GainLife {
            player: trig.controller,
            amount: total_lost,
        });
    }
    effects
}
