// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Jeweled Spirit — `{3}{W}{W}` 3/3 Spirit with Flying.
//! "Sacrifice two lands: This creature gains protection from artifacts
//! or from the color of your choice until end of turn."

use arcana_core::effects::{Effect, KeywordAbility, ProtectionQuality};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Jeweled Spirit");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "Sacrifice two lands: This creature gains protection from artifacts or from the color of your choice until end of turn.".into(),
            cost: ActivationCost {
                sacrifice_other: Some(ObjectFilter::permanent().with_types(TypeLine::LAND.into())),
                sacrifice_other_count: 2,
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: grant_protection,
        }),
    )
}

fn grant_protection(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // One choice of six, made as the ability resolves.
    let gains = |quality| Effect::GrantKeyword {
        target: ctx.source,
        keyword: KeywordAbility::Protection(quality),
        duration: Duration::EndOfTurn,
    };
    let artifacts = ProtectionQuality::CardType(TypeLine::ARTIFACT.into());
    let mut options = vec![("Artifacts".to_string(), gains(artifacts))];
    options.extend(Color::all().into_iter().map(|c| (format!("{c:?}"), gains(ProtectionQuality::Color(c)))));
    vec![Effect::ChooseOne { chooser: ctx.controller, options }]
}
