// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Crescent Island Temple — `{3}{R}` Legendary Enchantment — Shrine.
//! "When Crescent Island Temple enters, for each Shrine you control, create a
//! 1/1 red Monk creature token with prowess. (Whenever you cast a noncreature
//! spell, it gets +1/+1 until end of turn.)
//! Whenever another Shrine you control enters, create a 1/1 red Monk creature
//! token with prowess."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Crescent Island Temple");
    let shrine = reg.interner_mut().intern("Shrine");
    let _monk = reg.interner_mut().intern("Monk");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shrine);
    let another_shrine = shrines_you_control(reg).excluding_source();
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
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

/// The Shrines are counted as the ability resolves.
fn on_enter(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let x = script::count_matching(state, &shrines_you_control(reg), trig.controller);
    (0..x).map(|_| create_monk(trig.controller, reg)).collect()
}

fn on_another_shrine(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    vec![create_monk(trig.controller, reg)]
}

/// A 1/1 red Monk creature token with prowess.
fn create_monk(controller: PlayerId, reg: &CardRegistry) -> Effect {
    let monk = reg.interner().lookup("Monk").expect("Monk interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(monk);
    Effect::CreateToken {
        controller,
        token: TokenDefinition {
            name: monk,
            colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![KeywordAbility::Prowess],
            abilities: Vec::new(),
        },
    }
}
