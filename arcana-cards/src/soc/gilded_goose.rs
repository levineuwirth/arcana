// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gilded Goose — `{G}` 0/2 Creature — Bird with Flying.
//! "When this creature enters, create a Food token."
//! "{1}{G}, {T}: Create a Food token."
//! "{T}, Sacrifice a Food: Add one mana of any color."
//!
//! Flying is a base keyword (Food is a commodity-token type, not a keyword).
//! The ETB trigger and the {1}{G}, {T} ability each create a Food token via
//! CreateCommodityToken (which wires the printed Food activation).

use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, ManaColor, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gilded Goose");
    let bird = reg.interner_mut().intern("Bird");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);

    let food = script::subtype_filter(reg, "Food");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: make_food,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{G}, {T}: Create a Food token.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{G}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: make_food_activated,
            })
            .with_activated_ability(food_mana(food.clone(), "{T}, Sacrifice a Food: Add {W}.", |_, ctx, _| add(ctx, ManaColor::White)))
            .with_activated_ability(food_mana(food.clone(), "{T}, Sacrifice a Food: Add {U}.", |_, ctx, _| add(ctx, ManaColor::Blue)))
            .with_activated_ability(food_mana(food.clone(), "{T}, Sacrifice a Food: Add {B}.", |_, ctx, _| add(ctx, ManaColor::Black)))
            .with_activated_ability(food_mana(food.clone(), "{T}, Sacrifice a Food: Add {R}.", |_, ctx, _| add(ctx, ManaColor::Red)))
            .with_activated_ability(food_mana(food, "{T}, Sacrifice a Food: Add {G}.", |_, ctx, _| add(ctx, ManaColor::Green))),
    )
}

fn make_food(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::CreateCommodityToken {
        controller: trig.controller,
        kind: CommodityToken::Food,
        count: 1,
    }]
}

fn make_food_activated(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::CreateCommodityToken {
        controller: ctx.controller,
        kind: CommodityToken::Food,
        count: 1,
    }]
}

/// One ability for each color it can make, as Phyrexian Altar has.
fn food_mana(
    food: ObjectFilter,
    text: &str,
    effect: fn(&GameState, &ActivationContext, &CardRegistry) -> Vec<Effect>,
) -> ActivatedAbilityDef {
    ActivatedAbilityDef {
        text: text.into(),
        cost: ActivationCost { tap: true, sacrifice_other: Some(food), ..ActivationCost::default() },
        target_requirements: Vec::new(),
        is_mana_ability: true,
        is_loyalty_ability: false,
        activation_zone: ActivationZone::Battlefield,
        is_instant_speed: false,
        face_gate: None,
        effect,
    }
}

fn add(ctx: &ActivationContext, color: ManaColor) -> Vec<Effect> {
    vec![Effect::AddMana { player: ctx.controller, mana: vec![ManaUnit::plain(color, ctx.source)] }]
}
