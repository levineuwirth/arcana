// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kyoshi Island Plaza — `{3}{G}` Legendary Enchantment — Shrine.
//! "When Kyoshi Island Plaza enters, search your library for up to X basic land
//! cards, where X is the number of Shrines you control. Put those cards onto the
//! battlefield tapped, then shuffle.
//! Whenever another Shrine you control enters, search your library for a basic
//! land card, put it onto the battlefield tapped, then shuffle."

use arcana_core::effects::{Effect, SearchFor, SearchTo};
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
    let name = reg.interner_mut().intern("Kyoshi Island Plaza");
    let shrine = reg.interner_mut().intern("Shrine");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shrine);
    let another_shrine = shrines_you_control(reg).excluding_source();
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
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
    vec![basic_lands_enter_tapped(trig.controller, x)]
}

fn on_another_shrine(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![basic_lands_enter_tapped(trig.controller, 1)]
}

/// One search for up to `count` basic land cards, put onto the battlefield
/// tapped, and one shuffle.
fn basic_lands_enter_tapped(you: PlayerId, count: u32) -> Effect {
    let basic_land = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC));
    Effect::SearchLibrary {
        player: you,
        find: vec![SearchFor::up_to(count, basic_land, SearchTo::Battlefield { tapped: true })],
        different_names: false,
    }
}
