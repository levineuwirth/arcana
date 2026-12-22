// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sylvan Scavenging — `{1}{G}{G}` enchantment.
//! "At the beginning of your end step, choose one —
//! • Put a +1/+1 counter on target creature you control.
//! • Create a 3/3 green Raccoon creature token if you control a creature with
//!   power 4 or greater."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, ObjectOrPlayer, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sylvan Scavenging");
    let _raccoon = reg.interner_mut().intern("Raccoon");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: modal_dispatch_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Put a +1/+1 counter on target creature you control.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::creature()
                                    .controlled_by(ControllerConstraint::You),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        }],
                        effect: mode_add_counter,
                    },
                    TriggerMode {
                        description: "Create a 3/3 green Raccoon creature token if you control a creature with power 4 or greater.".into(),
                        target_requirements: Vec::new(),
                        effect: mode_create_raccoon_if_ferocious,
                    },
                ],
            ),
    )
}

fn modal_dispatch_placeholder(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn mode_add_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let id = match target {
        TargetChoice::Object(id) => *id,
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => *id,
        TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(_)) => {
            return Vec::new();
        }
    };
    vec![Effect::AddCounters {
        target: id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}

fn mode_create_raccoon_if_ferocious(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // Use layer-aware `script::power_of` so anthems, pumps, and CDAs count
    // toward power 4 or greater.
    let creatures = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let has_ferocious = script::ids_matching(state, &creatures, trig.controller)
        .into_iter()
        .any(|id| script::power_of(state, id) >= 4);
    if !has_ferocious {
        return Vec::new();
    }
    let Some(raccoon) = reg.interner().lookup("Raccoon") else {
        return Vec::new();
    };
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(raccoon);
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: raccoon,
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            keywords: vec![],
            abilities: vec![],
        },
    }]
}
