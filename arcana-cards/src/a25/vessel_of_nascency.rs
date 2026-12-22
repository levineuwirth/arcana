// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vessel of Nascency — `{G}` enchantment.
//! "{1}{G}, Sacrifice this enchantment: Reveal the top four cards of
//! your library. You may put an artifact, creature, enchantment, land,
//! or planeswalker card from among them into your hand. Put the rest
//! into your graveyard."

use arcana_core::effects::{DigRest, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vessel of Nascency");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(
            ActivatedAbilityDef {
                text: "{1}{G}, Sacrifice this enchantment: Reveal the top \
                       four cards of your library. You may put an artifact, \
                       creature, enchantment, land, or planeswalker card \
                       from among them into your hand. Put the rest into \
                       your graveyard."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{G}").expect("valid cost"),
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: dig_four_permanent_types,
            },
        ),
    )
}

fn dig_four_permanent_types(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::new().with_types_any(TypeLine(
        TypeLine::ARTIFACT
            | TypeLine::CREATURE
            | TypeLine::ENCHANTMENT
            | TypeLine::LAND
            | TypeLine::PLANESWALKER,
    ));
    vec![Effect::DigTopN {
        player: ctx.controller,
        count: 4,
        filter: Some(filter),
        rest: DigRest::Graveyard,
    }]
}
