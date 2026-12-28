// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kaima, the Fractured Calm — `{2}{R}{G}` 3/3 red-green Legendary Creature — Spirit.
//! "At the beginning of your end step, goad each creature your opponents control that's
//! enchanted by an Aura you control. Put a +1/+1 counter on Kaima for each creature
//! goaded this way."
//! GAP: "each creature enchanted by an Aura you control" filter not in ObjectFilter.

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kaima, the Fractured Calm");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}{G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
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
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: end_step_goad,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn end_step_goad(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "each creature your opponents control that's enchanted by an Aura you
    // control", as the ability resolves.
    let aura = reg.interner().lookup("Aura");
    let yours = |id: ObjectId| state.objects.get(id).is_some_and(|a| a.controller == trig.controller)
        && aura.is_some_and(|sub| state.has_subtype_now(id, sub));
    let ids: Vec<ObjectId> = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
        trig.controller,
    ).into_iter()
        .filter(|id| state.objects.get(*id)
            .is_some_and(|o| o.attachments.iter().any(|&a| yours(a))))
        .collect();
    let goaded_count = ids.len() as u32;
    let mut effects: Vec<Effect> = ids.into_iter().map(|id| Effect::Goad {
        target: id,
        goader: trig.controller,
        duration: Duration::UntilYourNextTurn(trig.controller),
    }).collect();
    if goaded_count > 0 {
        effects.push(Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: goaded_count,
        });
    }
    effects
}
