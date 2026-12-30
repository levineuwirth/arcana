// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nemesis Phoenix — `{3}{R}{R}` 4/2 red Phoenix with Flying.
//! "{2}{R}: Return this card from your graveyard to the battlefield tapped
//! and attacking. Activate only during the declare attackers step and only
//! if you're attacking two or more opponents."
//!
//! Whom the returned Phoenix attacks is not chosen: the engine takes the player
//! its controller's first attacker attacks (as for every card put onto the
//! battlefield attacking).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::turn::Step;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nemesis Phoenix");
    let phoenix = reg.interner_mut().intern("Phoenix");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(phoenix);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{R}: Return this card from your graveyard to the battlefield tapped and attacking. Activate only during the declare attackers step and only if you're attacking two or more opponents.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{R}").expect("valid cost"),
                    activation_condition: Some(attacking_two_opponents),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Graveyard,
                is_instant_speed: true,
                face_gate: None,
                effect: return_from_graveyard,
            }),
    )
}

fn attacking_two_opponents(state: &GameState, _source: ObjectId, you: PlayerId, _reg: &CardRegistry) -> bool {
    let Some(combat) = state.combat.as_ref() else { return false; };
    let mut attacked: Vec<PlayerId> = combat.attackers.iter()
        .filter(|a| state.objects.get(a.object_id).is_some_and(|o| o.controller == you))
        .map(|a| a.defending_player)
        .collect();
    attacked.sort_unstable();
    attacked.dedup();
    state.active_player() == you && state.turn.step == Step::DeclareAttackers && attacked.len() >= 2
}

fn return_from_graveyard(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::PutOntoBattlefieldTappedAttacking { target: ctx.source, controller: ctx.controller }]
}
