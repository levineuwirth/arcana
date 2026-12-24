// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Spirit Oasis — `{2}{U}` Legendary Enchantment — Shrine.
//! "When The Spirit Oasis enters, draw a card for each Shrine you control.
//! Whenever another Shrine you control enters, draw a card."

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
use arcana_core::types::{CardId, ColorSet, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Spirit Oasis");
    let shrine = reg.interner_mut().intern("Shrine");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shrine);
    let another_shrine = shrines_you_control(reg).excluding_source();
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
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
    if x == 0 {
        return Vec::new();
    }
    vec![Effect::DrawCards { player: trig.controller, count: x }]
}

fn on_another_shrine(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards { player: trig.controller, count: 1 }]
}
