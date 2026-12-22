// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pah-Wraith — `{5}{R}{R}` 4/4 Wraith with First strike and Haste.
//! "Strange new worlds — Whenever this creature attacks, creatures you control
//! get +X/+0 until end of turn, where X is the number of differently named
//! lands you control."

use std::collections::HashSet;

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pah-Wraith");
    let wraith = reg.interner_mut().intern("Wraith");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wraith);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::FirstStrike, KeywordAbility::Haste],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfAttacks,
            intervening_if: None,
            effect: on_attack_strange_new_worlds,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn count_differently_named_lands(state: &GameState, you: PlayerId) -> u32 {
    let mut names = HashSet::new();
    for obj in state.objects.objects_in_zone(Zone::Battlefield) {
        if obj.controller != you {
            continue;
        }
        let Some(chars) = state.characteristics_view(obj.id) else {
            continue;
        };
        if chars.types.is_land() && chars.name != 0 {
            names.insert(chars.name);
        }
    }
    names.len() as u32
}

fn on_attack_strange_new_worlds(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let x = count_differently_named_lands(state, trig.controller) as i32;
    if x <= 0 {
        return Vec::new();
    }
    let ids = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        trig.controller,
    );
    ids.into_iter()
        .map(|id| Effect::Pump {
            target: id,
            power: x,
            toughness: 0,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        })
        .collect()
}
