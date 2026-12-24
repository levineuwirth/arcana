// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fire Nation Engineer — `{2}{B}` 2/3 Human Artificer.
//! "Raid — At the beginning of your end step, if you attacked this turn, put a
//! +1/+1 counter on another target creature or Vehicle you control."

use std::sync::OnceLock;

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PlayerId, PtValue, SmallString, StringInterner, SubtypeSet,
    TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fire Nation Engineer");
    let human = reg.interner_mut().intern("Human");
    let artificer = reg.interner_mut().intern("Artificer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(artificer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::End,
                whose: ControllerConstraint::You,
            },
            intervening_if: Some(if_you_attacked),
            effect: put_counter,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter {
                        custom: Some(is_creature_or_vehicle),
                        ..ObjectFilter::permanent()
                    }
                    .controlled_by(ControllerConstraint::You)
                    .excluding_source(),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
        }),
    )
}

/// The handle of "Vehicle". Every interner gives the rules' subtypes the same
/// handles (`arcana_core::types::ARTIFACT_TYPES`), so a filter function, which
/// has no registry, can name one.
fn vehicle() -> SmallString {
    static VEHICLE: OnceLock<SmallString> = OnceLock::new();
    *VEHICLE.get_or_init(|| {
        StringInterner::new().lookup("Vehicle").expect("Vehicle is a listed artifact type")
    })
}

fn is_creature_or_vehicle(permanent: &GameObject, state: &GameState) -> bool {
    state
        .characteristics_view(permanent.id)
        .is_some_and(|c| c.types.is_creature() || c.subtypes.contains(vehicle()))
}

fn if_you_attacked(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    conditions::you_attacked_this_turn(state, you)
}

fn put_counter(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
