// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Southern Air Temple — `{3}{W}` Legendary Enchantment — Shrine.
//! "When Southern Air Temple enters, put X +1/+1 counters on each creature you
//! control, where X is the number of Shrines you control.
//! Whenever another Shrine you control enters, put a +1/+1 counter on each
//! creature you control."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PlayerId, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Southern Air Temple");
    let shrine = reg.interner_mut().intern("Shrine");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shrine);
    let another_shrine = shrines_you_control(reg).excluding_source();
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: on_enter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: another_shrine,
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: on_another_shrine,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// Shrines you control. Shrine is an enchantment type (CR 205.3h), so the
/// filter asks for an enchantment: a creature that is every creature type is
/// not a Shrine.
fn shrines_you_control(reg: &CardRegistry) -> ObjectFilter {
    script::subtype_filter(reg, "Shrine")
        .with_types(TypeLine::ENCHANTMENT.into())
        .controlled_by(ControllerConstraint::You)
}

/// X is the number of Shrines you control as the ability resolves.
fn on_enter(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let x = script::count_matching(state, &shrines_you_control(reg), trig.controller);
    counters_on_your_creatures(state, trig.controller, x)
}

fn on_another_shrine(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    counters_on_your_creatures(state, trig.controller, 1)
}

/// Put `count` +1/+1 counters on each creature `you` control.
fn counters_on_your_creatures(state: &GameState, you: PlayerId, count: u32) -> Vec<Effect> {
    if count == 0 {
        return Vec::new();
    }
    let creatures = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    script::ids_matching(state, &creatures, you)
        .into_iter()
        .map(|target| Effect::AddCounters {
            target,
            kind: CounterKind::PlusOnePlusOne,
            count,
        })
        .collect()
}
