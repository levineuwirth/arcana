// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dimensional Infiltrator — `{1}{U}` 2/1 colorless Eldrazi (Devoid) with Flash
//! and Flying.
//! "Devoid. Flash. Flying. {1}{C}: Target opponent exiles the top card of their
//! library. If it's a land card, you may return this creature to its owner's
//! hand."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dimensional Infiltrator");
    let eldrazi = reg.interner_mut().intern("Eldrazi");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(eldrazi);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Flash, KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{1}{C}: Target opponent exiles the top card of their library. If it's a land card, you may return this creature to its owner's hand.".into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{1}{C}").expect("valid cost"),
                ..ActivationCost::default()
            },
            target_requirements: vec![TargetRequirement::target_opponent()],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: exile_top_opponent_library,
        }),
    )
}

fn exile_top_opponent_library(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(opponent)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    if (*opponent as usize) >= state.players.len() {
        return Vec::new();
    }
    let Some(top_id) = state.top_of_library(*opponent) else {
        return Vec::new();
    };
    let is_land = state.objects.get(top_id).is_some_and(|o| o.is_land());
    let mut effects = vec![Effect::ExilePermanent { target: top_id }];
    if is_land {
        effects.push(Effect::May {
            player: ctx.controller,
            then: Box::new(Effect::ReturnToHand { target: ctx.source }),
            otherwise: None,
        });
    }
    effects
}
