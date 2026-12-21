// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Relic of Progenitus — `{1}` artifact.
//! "{T}: Target player exiles a card from their graveyard.
//! {1}, Exile this artifact: Exile all graveyards. Draw a card."

use arcana_core::effects::{Effect, PickAction};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Relic of Progenitus");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Target player exiles a card from their graveyard.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: vec![TargetRequirement::target_player()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: exile_one_from_target_yard,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}, Exile this artifact: Exile all graveyards. Draw a card.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}").expect("valid cost"),
                    exile_self: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: exile_all_yards_and_draw,
            }),
    )
}

fn exile_one_from_target_yard(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(target_player)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ChooseNFromZone {
        chooser: *target_player,
        zone: Zone::Graveyard(*target_player),
        filter: ObjectFilter::default(),
        min: 1,
        max: 1,
        action: PickAction::Exile,
    }]
}

fn exile_all_yards_and_draw(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let any_card = ObjectFilter::default();
    let mut ids = Vec::new();
    for p in script::all_players(state) {
        ids.extend(script::graveyard_ids_matching(
            state,
            &any_card,
            p,
            ctx.controller,
        ));
    }
    let mut effects = Vec::new();
    if !ids.is_empty() {
        effects.push(Effect::ForEach {
            targets: ids,
            effect: Box::new(Effect::ExileFromGraveyard {
                target: NULL_OBJECT_ID,
            }),
        });
    }
    effects.push(Effect::DrawCards {
        player: ctx.controller,
        count: 1,
    });
    effects
}
