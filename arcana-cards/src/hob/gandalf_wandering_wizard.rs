// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gandalf, Wandering Wizard — `{4}{U}` 4/5 Legendary Avatar Wizard with Ward {3}.
//! "Ward {3}
//! {6}: Gandalf's owner shuffles him into their library and draws three cards."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gandalf, Wandering Wizard");
    let avatar = reg.interner_mut().intern("Avatar");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(avatar);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![KeywordAbility::Ward(
            ManaCost::parse("{3}").expect("valid cost"),
        )],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{6}: Gandalf's owner shuffles him into their library and draws three cards."
                .into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{6}").expect("valid cost"),
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: shuffle_and_draw_three,
        }),
    )
}

fn shuffle_and_draw_three(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let owner = state
        .object_or_lki(ctx.source)
        .map(|o| o.owner)
        .unwrap_or(ctx.controller);
    let mut effects = Vec::new();
    if state
        .objects
        .get(ctx.source)
        .is_some_and(|o| o.zone.is_battlefield())
    {
        effects.push(Effect::PutOnBottomOfLibrary { target: ctx.source });
    }
    effects.push(Effect::Shuffle { player: owner });
    effects.push(Effect::DrawCards {
        player: owner,
        count: 3,
    });
    effects
}
