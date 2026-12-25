// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gideon's Memorial — `{1}{W}` Legendary Artifact.
//! "Creature tokens you control get +1/+0 and have vigilance.
//! {T}: Add one mana of any color. Spend this mana only to cast a
//! planeswalker spell.
//! {1}{W}, Discard this card: It deals 4 damage to target attacking or
//! blocking creature."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::{ManaCost, ManaRestrictions, ManaUnit, SpendRestriction};
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::types::{
    CardId, ColorSet, ManaColor, SupertypeSet, TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gideon's Memorial");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    let token_creatures = ObjectFilter::creature()
        .tokens_only()
        .controlled_by(ControllerConstraint::You);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![
                ContinuousEffect::filtered_pump(
                    NULL_OBJECT_ID,
                    token_creatures.clone(),
                    1,
                    0,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::filtered_keyword(
                    NULL_OBJECT_ID,
                    token_creatures,
                    KeywordAbility::Vigilance,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_activated_ability(pw_mana_ability("{T}: Add {W}. Spend this mana only to cast a planeswalker spell.", add_white))
            .with_activated_ability(pw_mana_ability("{T}: Add {U}. Spend this mana only to cast a planeswalker spell.", add_blue))
            .with_activated_ability(pw_mana_ability("{T}: Add {B}. Spend this mana only to cast a planeswalker spell.", add_black))
            .with_activated_ability(pw_mana_ability("{T}: Add {R}. Spend this mana only to cast a planeswalker spell.", add_red))
            .with_activated_ability(pw_mana_ability("{T}: Add {G}. Spend this mana only to cast a planeswalker spell.", add_green))
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{W}, Discard this card: It deals 4 damage to target attacking or blocking creature.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{W}").expect("valid cost"),
                    discard_self: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().attacking_or_blocking_only(),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Hand,
                is_instant_speed: true,
                face_gate: None,
                effect: channel_damage,
            }),
    )
}

fn pw_mana_ability(
    text: &str,
    effect: fn(&GameState, &ActivationContext, &CardRegistry) -> Vec<Effect>,
) -> ActivatedAbilityDef {
    ActivatedAbilityDef {
        text: text.into(),
        cost: ActivationCost::tap_only(),
        target_requirements: Vec::new(),
        is_mana_ability: true,
        is_loyalty_ability: false,
        activation_zone: ActivationZone::Battlefield,
        is_instant_speed: false,
        face_gate: None,
        effect,
    }
}

fn add_pw_mana(ctx: &ActivationContext, color: ManaColor) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit {
            color,
            source: ctx.source,
            restrictions: ManaRestrictions {
                spend_only_on: Some(SpendRestriction::OnlyCastSpellsOfType(
                    TypeLine::PLANESWALKER.into(),
                )),
                is_snow: false,
            },
            kept_until_end_of_turn: false,
            kept_until_end_of_combat: false,
        }],
    }]
}

fn add_white(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_pw_mana(ctx, ManaColor::White)
}

fn add_blue(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_pw_mana(ctx, ManaColor::Blue)
}

fn add_black(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_pw_mana(ctx, ManaColor::Black)
}

fn add_red(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_pw_mana(ctx, ManaColor::Red)
}

fn add_green(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_pw_mana(ctx, ManaColor::Green)
}

fn channel_damage(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: ctx.source,
        target: DamageTarget::Object(*id),
        amount: 4,
    }]
}
