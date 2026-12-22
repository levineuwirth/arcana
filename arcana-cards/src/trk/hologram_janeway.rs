// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hologram Janeway — `{2}{W}` 3/3 white Legendary Artifact Creature — Illusion
//! Officer.
//! "Whenever you attack while creatures you control have total power 8 or
//! greater, put a +1/+1 counter on target creature."

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hologram Janeway");
    let illusion = reg.interner_mut().intern("Illusion");
    let officer = reg.interner_mut().intern("Officer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(illusion);
    subtypes.0.insert(officer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(you_attack),
                intervening_if: Some(total_power_at_least_eight),
                effect: put_counter_on_target,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement::target_creature()],
            })
            .with_trigger_time_condition(1),
    )
}

fn you_attack(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    let GameEvent::AttacksDeclared { attackers } = event else {
        return false;
    };
    if attackers.is_empty() {
        return false;
    }
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    attackers.iter().any(|d| {
        state
            .object_or_lki(d.attacker)
            .is_some_and(|o| o.controller == you)
    })
}

fn total_power_at_least_eight(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let total: i32 = script::ids_matching(state, &filter, you)
        .into_iter()
        .map(|id| script::power_of(state, id))
        .sum();
    total >= 8
}

fn put_counter_on_target(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
