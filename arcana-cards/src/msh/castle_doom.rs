// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Castle Doom — nonbasic land (MSH).
//! "{T}: Add {C}.
//! {T}: Add one mana of any color. Spend this mana only to cast an artifact spell.
//! {3}, {T}, Sacrifice an artifact: Create a 3/3 colorless Robot Villain artifact creature token named Doombot. Activate only as a sorcery."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::{ManaCost, ManaRestrictions, ManaUnit, SpendRestriction};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, ManaColor, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Castle Doom");
    let _ = reg.interner_mut().intern("Doombot");
    let _ = reg.interner_mut().intern("Robot");
    let _ = reg.interner_mut().intern("Villain");
    let chars = Characteristics {
        name,
        mana_cost: None,
        colors: ColorSet::new(),
        types: TypeLine::LAND.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add {C}.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_colorless_mana,
            })
            .with_activated_ability(artifact_mana_ability("{T}: Add {W}. Spend this mana only to cast an artifact spell.", add_artifact_white))
            .with_activated_ability(artifact_mana_ability("{T}: Add {U}. Spend this mana only to cast an artifact spell.", add_artifact_blue))
            .with_activated_ability(artifact_mana_ability("{T}: Add {B}. Spend this mana only to cast an artifact spell.", add_artifact_black))
            .with_activated_ability(artifact_mana_ability("{T}: Add {R}. Spend this mana only to cast an artifact spell.", add_artifact_red))
            .with_activated_ability(artifact_mana_ability("{T}: Add {G}. Spend this mana only to cast an artifact spell.", add_artifact_green))
            .with_activated_ability(ActivatedAbilityDef {
                text: "{3}, {T}, Sacrifice an artifact: Create a 3/3 colorless Robot Villain artifact creature token named Doombot. Activate only as a sorcery.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{3}").expect("valid cost"),
                    tap: true,
                    sacrifice_other: Some(
                        ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
                    ),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: create_doombot,
            }),
    )
}

fn artifact_mana_ability(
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

fn artifact_mana_unit(color: ManaColor, ctx: &ActivationContext) -> ManaUnit {
    ManaUnit {
        color,
        source: ctx.source,
        restrictions: ManaRestrictions {
            spend_only_on: Some(SpendRestriction::OnlyCastSpellsOfType(
                TypeLine::ARTIFACT.into(),
            )),
            is_snow: false,
        },
        kept_until_end_of_turn: false,
        kept_until_end_of_combat: false,
    }
}

fn add_colorless_mana(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(ManaColor::Colorless, ctx.source)],
    }]
}

fn add_artifact_white(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![artifact_mana_unit(ManaColor::White, ctx)],
    }]
}

fn add_artifact_blue(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![artifact_mana_unit(ManaColor::Blue, ctx)],
    }]
}

fn add_artifact_black(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![artifact_mana_unit(ManaColor::Black, ctx)],
    }]
}

fn add_artifact_red(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![artifact_mana_unit(ManaColor::Red, ctx)],
    }]
}

fn add_artifact_green(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![artifact_mana_unit(ManaColor::Green, ctx)],
    }]
}

fn create_doombot(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let name = reg.interner().lookup("Doombot").unwrap_or_default();
    let robot = reg.interner().lookup("Robot").unwrap_or_default();
    let villain = reg.interner().lookup("Villain").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(robot);
    subtypes.0.insert(villain);
    vec![Effect::CreateToken {
        controller: ctx.controller,
        token: TokenDefinition {
            name,
            colors: ColorSet::colorless(),
            types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            subtypes,
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            keywords: Vec::new(),
            abilities: Vec::new(),
        },
    }]
}
