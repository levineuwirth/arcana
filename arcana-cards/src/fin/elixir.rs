// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Elixir — `{1}` Artifact.
//! "This artifact enters tapped.
//! {5}, {T}, Exile this artifact: Shuffle all nonland cards from your graveyard
//! into your library. You gain life equal to the number of cards shuffled into
//! your library this way."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry, EntersWithSpec,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Elixir");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Tapped)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{5}, {T}, Exile this artifact: Shuffle all nonland cards from your \
                       graveyard into your library. You gain life equal to the number of cards \
                       shuffled into your library this way."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{5}").expect("valid cost"),
                    tap: true,
                    exile_self: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: shuffle_and_gain_life,
            }),
    )
}

fn shuffle_and_gain_life(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let nonland = ObjectFilter::new().without_types(TypeLine::LAND.into());
    let ids = script::graveyard_ids_matching(state, &nonland, ctx.controller, ctx.controller);
    let count = ids.len() as u32;
    let mut effects: Vec<Effect> = ids
        .into_iter()
        .map(|id| Effect::PutOnBottomOfLibrary { target: id })
        .collect();
    effects.push(Effect::Shuffle {
        player: ctx.controller,
    });
    if count > 0 {
        effects.push(Effect::GainLife {
            player: ctx.controller,
            amount: count,
        });
    }
    effects
}
