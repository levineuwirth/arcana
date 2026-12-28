// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Audacious Reshapers — `{2}{R}` 3/3 Human Artificer.
//! "{T}, Sacrifice an artifact: Reveal cards from the top of your library until
//! you reveal an artifact card. Put that card onto the battlefield and the rest
//! on the bottom of your library in a random order. This creature deals damage
//! to you equal to the number of cards revealed this way."

use arcana_core::effects::{DigRest, Effect, RevealDest};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Audacious Reshapers");
    let human = reg.interner_mut().intern("Human");
    let artificer = reg.interner_mut().intern("Artificer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(artificer);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Sacrifice an artifact: Reveal cards from the top of your library until you reveal an artifact card. Put that card onto the battlefield and the rest on the bottom of your library in a random order. This creature deals damage to you equal to the number of cards revealed this way.".into(),
                cost: ActivationCost {
                    tap: true,
                    sacrifice_other: Some(ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into())),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: reveal_to_an_artifact,
            }),
    )
}

fn reveal_to_an_artifact(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let artifact = ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..ObjectFilter::default() };
    let library = &state.player(ctx.controller).library_top_to_bottom;
    // Without an artifact in it, all of it is revealed.
    let revealed = library.iter()
        .position(|id| state.objects.get(*id).is_some_and(|o| artifact.matches(o, state, ctx.controller)))
        .map_or(library.len(), |above| above + 1) as u32;
    vec![
        Effect::RevealUntil {
            player: ctx.controller, filter: artifact, found_dest: RevealDest::Battlefield,
            rest: DigRest::BottomRandom, max_reveal: None,
        },
        Effect::DealDamage { source: ctx.source, target: DamageTarget::Player(ctx.controller), amount: revealed },
    ]
}
