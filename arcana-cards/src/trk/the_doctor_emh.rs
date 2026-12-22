// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Doctor, EMH — `{3}{G/W}{G/W}` 3/3 green/white Legendary Artifact
//! Creature — Illusion Doctor.
//! "When The Doctor enters, put a +1/+1 counter on target creature. Then put a
//! +1/+1 counter on each creature you control with a counter on it."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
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
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Doctor, EMH");
    let illusion = reg.interner_mut().intern("Illusion");
    let doctor = reg.interner_mut().intern("Doctor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(illusion);
    subtypes.0.insert(doctor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G/W}{G/W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_triggered_ability(
        TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: etb_counters_then_bolster_all_with_counters,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement::target_creature()],
        },
    ))
}

fn etb_counters_then_bolster_all_with_counters(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let target_id = *id;
    let mut effects = vec![Effect::AddCounters {
        target: target_id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }];

    let filter = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .with_any_counter();
    let mut second_wave = script::ids_matching(state, &filter, trig.controller);
    // Step 1 places a +1/+1 counter on `target_id`; if you control it and it
    // didn't already have a counter, it also qualifies for step 2.
    if !second_wave.contains(&target_id)
        && state
            .objects
            .get(target_id)
            .is_some_and(|o| o.zone.is_battlefield() && o.controller == trig.controller)
        && state.is_creature_now(target_id)
    {
        second_wave.push(target_id);
    }

    if !second_wave.is_empty() {
        effects.push(Effect::ForEach {
            targets: second_wave,
            effect: Box::new(Effect::AddCounters {
                target: NULL_OBJECT_ID,
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            }),
        });
    }

    effects
}
