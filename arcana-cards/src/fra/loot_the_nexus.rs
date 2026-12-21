// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Loot, the Nexus — `{2}{G}` 2/1 Legendary Creature — Beast Noble.
//! "{T}: Choose a color. Add one mana of that color for each different
//! power among creatures you control."

use arcana_core::effects::Effect;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{
    CardId, ColorSet, ManaColor, PlayerId, PtValue, SubtypeSet, SupertypeSet,
    TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Loot, the Nexus");
    let beast = reg.interner_mut().intern("Beast");
    let noble = reg.interner_mut().intern("Noble");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(beast);
    subtypes.0.insert(noble);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(mana_ability("{T}: Add {W} for each different power among creatures you control.", add_white))
            .with_activated_ability(mana_ability("{T}: Add {U} for each different power among creatures you control.", add_blue))
            .with_activated_ability(mana_ability("{T}: Add {B} for each different power among creatures you control.", add_black))
            .with_activated_ability(mana_ability("{T}: Add {R} for each different power among creatures you control.", add_red))
            .with_activated_ability(mana_ability("{T}: Add {G} for each different power among creatures you control.", add_green)),
    )
}

fn mana_ability(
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

fn distinct_creature_powers(state: &GameState, controller: PlayerId) -> usize {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let mut powers: Vec<i32> = script::ids_matching(state, &filter, controller)
        .into_iter()
        .map(|id| script::power_of(state, id))
        .collect();
    powers.sort_unstable();
    powers.dedup();
    powers.len()
}

fn add_mana_for_distinct_powers(
    state: &GameState,
    ctx: &ActivationContext,
    color: ManaColor,
) -> Vec<Effect> {
    let count = distinct_creature_powers(state, ctx.controller);
    if count == 0 {
        return Vec::new();
    }
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(color, ctx.source); count],
    }]
}

fn add_white(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_mana_for_distinct_powers(state, ctx, ManaColor::White)
}

fn add_blue(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_mana_for_distinct_powers(state, ctx, ManaColor::Blue)
}

fn add_black(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_mana_for_distinct_powers(state, ctx, ManaColor::Black)
}

fn add_red(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_mana_for_distinct_powers(state, ctx, ManaColor::Red)
}

fn add_green(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    add_mana_for_distinct_powers(state, ctx, ManaColor::Green)
}
