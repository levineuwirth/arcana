// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Northern Air Temple — `{B}` Legendary Enchantment — Shrine.
//! "When Northern Air Temple enters, each opponent loses X life and you gain X
//! life, where X is the number of Shrines you control.
//! Whenever another Shrine you control enters, each opponent loses 1 life and
//! you gain 1 life."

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
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Northern Air Temple");
    let shrine = reg.interner_mut().intern("Shrine");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shrine);
    let another_shrine = shrines_you_control(reg).excluding_source();
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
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
    drain(state, trig.controller, x)
}

fn on_another_shrine(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    drain(state, trig.controller, 1)
}

/// Each opponent loses `x` life and `you` gain `x` life, however many
/// opponents there are.
fn drain(state: &GameState, you: PlayerId, x: u32) -> Vec<Effect> {
    if x == 0 {
        return Vec::new();
    }
    let mut effects: Vec<Effect> = script::opponents(state, you)
        .into_iter()
        .map(|player| Effect::LoseLife { player, amount: x })
        .collect();
    effects.push(Effect::GainLife { player: you, amount: x });
    effects
}
