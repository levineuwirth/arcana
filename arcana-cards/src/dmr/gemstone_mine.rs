// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gemstone Mine — nonbasic land (Weatherlight, 1997).
//! "This land enters with three mining counters on it."
//! "{T}, Remove a mining counter from this land: Add one mana of any color.
//! If there are no mining counters on this land, sacrifice it."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry, EntersWithSpec,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, CounterKind, ManaColor, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gemstone Mine");
    let mining = reg.interner_mut().intern("mining");
    let mining_counter = CounterKind::Named(mining);
    let chars = Characteristics {
        name,
        mana_cost: None,
        colors: ColorSet::new(),
        types: TypeLine::LAND.into(),
        ..Default::default()
    };
    let mine_cost = || ActivationCost {
        tap: true,
        remove_self_counter: Some((mining_counter, 1)),
        ..ActivationCost::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: mining_counter,
                count: 3,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Remove a mining counter from this land: Add {W}. \
                       If there are no mining counters on this land, sacrifice \
                       it."
                    .into(),
                cost: mine_cost(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_white_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Remove a mining counter from this land: Add {U}. \
                       If there are no mining counters on this land, sacrifice \
                       it."
                    .into(),
                cost: mine_cost(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_blue_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Remove a mining counter from this land: Add {B}. \
                       If there are no mining counters on this land, sacrifice \
                       it."
                    .into(),
                cost: mine_cost(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_black_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Remove a mining counter from this land: Add {R}. \
                       If there are no mining counters on this land, sacrifice \
                       it."
                    .into(),
                cost: mine_cost(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_red_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Remove a mining counter from this land: Add {G}. \
                       If there are no mining counters on this land, sacrifice \
                       it."
                    .into(),
                cost: mine_cost(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_green_mana,
            }),
    )
}

fn add_mana_and_check_mining(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
    color: ManaColor,
) -> Vec<Effect> {
    let mut effects = vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(color, ctx.source)],
    }];
    if let Some(mining) = reg.interner().lookup("mining") {
        if script::source_counter_count(state, ctx.source, CounterKind::Named(mining)) == 0 {
            effects.push(Effect::SacrificePermanent {
                target: ctx.source,
            });
        }
    }
    effects
}

fn add_white_mana(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    add_mana_and_check_mining(state, ctx, reg, ManaColor::White)
}

fn add_blue_mana(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    add_mana_and_check_mining(state, ctx, reg, ManaColor::Blue)
}

fn add_black_mana(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    add_mana_and_check_mining(state, ctx, reg, ManaColor::Black)
}

fn add_red_mana(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    add_mana_and_check_mining(state, ctx, reg, ManaColor::Red)
}

fn add_green_mana(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    add_mana_and_check_mining(state, ctx, reg, ManaColor::Green)
}
