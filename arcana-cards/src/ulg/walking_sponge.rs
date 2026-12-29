// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Walking Sponge — `{1}{U}` 1/1 blue Sponge. "{T}: Target creature loses your
//! choice of flying, first strike, or trample until end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Walking Sponge");
    let sponge = reg.interner_mut().intern("Sponge");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(sponge);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Target creature loses your choice of flying, first strike, or trample until end of turn.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: lose_a_keyword,
            }),
    )
}

fn lose_a_keyword(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else { return Vec::new(); };
    let lose = |name: &str, keyword| (name.to_string(), Effect::InstallContinuousEffect {
        effect: ContinuousEffect::remove_keyword(ctx.source, *id, keyword, Duration::EndOfTurn),
    });
    vec![Effect::ChooseOne {
        chooser: ctx.controller,
        options: vec![
            lose("Flying", KeywordAbility::Flying),
            lose("First strike", KeywordAbility::FirstStrike),
            lose("Trample", KeywordAbility::Trample),
        ],
    }]
}
