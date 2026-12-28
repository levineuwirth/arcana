// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Radiant, Serra Archangel — `{6}{W}` 6/4 Legendary Angel with Flying.
//! "Tap another untapped creature you control with flying: Radiant gains
//!  protection from the color of your choice until end of turn.
//!  Partner."

use arcana_core::actions::ChoiceFollowUp;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Radiant, Serra Archangel");
    let angel = reg.interner_mut().intern("Angel");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(angel);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{6}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(4)),
        // GAP: "Partner" — `KeywordAbility` has no Partner, and the engine has
        // no rule for two commanders.
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "Tap another untapped creature you control with flying: Radiant gains protection from the color of your choice until end of turn.".into(),
            cost: ActivationCost {
                tap_other: Some(
                    ObjectFilter::creature()
                        .with_keyword(KeywordAbility::Flying)
                        .excluding_source(),
                ),
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: gain_protection,
        }),
    )
}

/// The color is chosen as the ability resolves (CR 608.2d).
fn gain_protection(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::ChooseColor {
        chooser: ctx.controller,
        follow_up: Box::new(ChoiceFollowUp::GrantProtectionFromChosenColor {
            target: ctx.source,
            duration: Duration::EndOfTurn,
        }),
    }]
}
