// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! White Lotus Tile — `{4}` Artifact.
//! "This artifact enters tapped."
//! "{T}: Add X mana of any one color, where X is the greatest number of
//! creatures you control that have a creature type in common."
//!
//! The color choice is five mana abilities, one a color. X is counted as the
//! ability resolves. A creature that is every creature type (CR 702.73a)
//! shares each type of the rules' list with every other creature that has it.

use std::collections::BTreeMap;

use arcana_core::effects::Effect;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry, EntersWithSpec,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{
    is_creature_type, is_rules_creature_type, CardId, ColorSet, ManaColor, PlayerId, SmallString,
    TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("White Lotus Tile");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Tapped)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add X mana of any one color, where X is the greatest number of creatures you control that have a creature type in common. (White)".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_white_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add X mana of any one color, where X is the greatest number of creatures you control that have a creature type in common. (Blue)".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_blue_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add X mana of any one color, where X is the greatest number of creatures you control that have a creature type in common. (Black)".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_black_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add X mana of any one color, where X is the greatest number of creatures you control that have a creature type in common. (Red)".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: add_red_mana,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add X mana of any one color, where X is the greatest number of creatures you control that have a creature type in common. (Green)".into(),
                cost: ActivationCost::tap_only(),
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

/// The greatest number of creatures `you` control that have a creature type
/// in common: 1 for a lone creature with a creature type, 0 with none.
fn greatest_sharing_a_creature_type(state: &GameState, you: PlayerId) -> usize {
    let yours = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    // Creatures that are every creature type, and the others by type.
    let mut every = 0;
    let mut by_type: BTreeMap<SmallString, usize> = BTreeMap::new();
    for id in script::ids_matching(state, &yours, you) {
        let Some(chars) = state.characteristics_view(id) else { continue };
        let is_every = chars.every_creature_type;
        if is_every {
            every += 1;
        }
        for subtype in chars.subtypes.iter() {
            // Already counted in `every`, for the types that covers.
            let counted = is_every && is_rules_creature_type(subtype);
            if is_creature_type(subtype) && !counted {
                *by_type.entry(subtype).or_insert(0) += 1;
            }
        }
    }
    by_type
        .into_iter()
        .map(|(subtype, n)| if is_rules_creature_type(subtype) { n + every } else { n })
        .max()
        .unwrap_or(0)
        .max(every)
}

fn add_x_mana(state: &GameState, ctx: &ActivationContext, color: ManaColor) -> Vec<Effect> {
    let x = greatest_sharing_a_creature_type(state, ctx.controller);
    if x == 0 {
        return Vec::new();
    }
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(color, ctx.source); x],
    }]
}

fn add_white_mana(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    add_x_mana(state, ctx, ManaColor::White)
}

fn add_blue_mana(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    add_x_mana(state, ctx, ManaColor::Blue)
}

fn add_black_mana(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    add_x_mana(state, ctx, ManaColor::Black)
}

fn add_red_mana(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    add_x_mana(state, ctx, ManaColor::Red)
}

fn add_green_mana(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    add_x_mana(state, ctx, ManaColor::Green)
}
