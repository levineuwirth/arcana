// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cantankerous Captain — `{2}{R}` 2/3 red Creature — Tellarite Officer.
//! "At the beginning of combat on your turn, target creature you control gets
//! +1/+0 until end of turn. Then that creature gains menace until end of turn
//! if creatures you control have total power 8 or greater."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cantankerous Captain");
    let tellarite = reg.interner_mut().intern("Tellarite");
    let officer = reg.interner_mut().intern("Officer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(tellarite);
    subtypes.0.insert(officer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_triggered_ability(
        TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::PhaseBegins {
                phase: Phase::Combat,
                whose: ControllerConstraint::You,
            },
            intervening_if: None,
            effect: combat_pump_and_maybe_menace,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
        },
    ))
}

fn combat_pump_and_maybe_menace(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let target_id = *id;
    let your_creatures = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        trig.controller,
    );
    // "Then that creature gains menace ... if creatures you control have total
    // power 8 or greater": the +1/+0 pump has already applied before the check.
    let total_power_after: i32 = your_creatures
        .iter()
        .map(|&cid| script::power_of(state, cid))
        .sum::<i32>()
        + if your_creatures.contains(&target_id) {
            1
        } else {
            0
        };
    let keywords = if total_power_after >= 8 {
        vec![KeywordAbility::Menace]
    } else {
        vec![]
    };
    vec![Effect::Pump {
        target: target_id,
        power: 1,
        toughness: 0,
        duration: Duration::EndOfTurn,
        keywords,
    }]
}
