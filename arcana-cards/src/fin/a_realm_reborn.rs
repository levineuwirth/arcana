// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A Realm Reborn — `{4}{G}{G}` green enchantment.
//! "Other permanents you control have '{T}: Add one mana of any color.'"

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, ManaColor, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("A Realm Reborn");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    let other_yours = ObjectFilter::permanent()
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_grant_activated(
            NULL_OBJECT_ID,
            other_yours.clone(),
            tap_mana_ability("{T}: Add {W}.", add_white),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_grant_activated(
            NULL_OBJECT_ID,
            other_yours.clone(),
            tap_mana_ability("{T}: Add {U}.", add_blue),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_grant_activated(
            NULL_OBJECT_ID,
            other_yours.clone(),
            tap_mana_ability("{T}: Add {B}.", add_black),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_grant_activated(
            NULL_OBJECT_ID,
            other_yours.clone(),
            tap_mana_ability("{T}: Add {R}.", add_red),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_grant_activated(
            NULL_OBJECT_ID,
            other_yours,
            tap_mana_ability("{T}: Add {G}.", add_green),
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn tap_mana_ability(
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

fn add_mana_of(ctx: &ActivationContext, color: ManaColor) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(color, ctx.source)],
    }]
}

fn add_white(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {
    add_mana_of(ctx, ManaColor::White)
}
fn add_blue(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {
    add_mana_of(ctx, ManaColor::Blue)
}
fn add_black(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {
    add_mana_of(ctx, ManaColor::Black)
}
fn add_red(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {
    add_mana_of(ctx, ManaColor::Red)
}
fn add_green(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {
    add_mana_of(ctx, ManaColor::Green)
}
