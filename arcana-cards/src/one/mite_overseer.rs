// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mite Overseer — `{3}{W}` 4/2 Phyrexian Soldier with First strike.
//! "During your turn, creature tokens you control get +1/+0 and have
//! first strike."
//! "{3}{W/P}: Create a 1/1 colorless Phyrexian Mite artifact creature
//! token with toxic 1 and 'This token can't block.'"
//!
//! First strike is a base keyword. The activated
//! ability mints the Mite token (with Toxic 1 and its printed "can't block"
//! static).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::effects::TokenDefinition;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mite Overseer");
    // A token is named for all its subtypes, as printed (CR 111.4).
    let _ = reg.interner_mut().intern("Phyrexian Mite");
    let phyrexian = reg.interner_mut().intern("Phyrexian");
    let soldier = reg.interner_mut().intern("Soldier");
    // Pre-intern token subtypes so the resolver can recover them.
    let _mite = reg.interner_mut().intern("Mite");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(phyrexian);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::FirstStrike],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![
                ContinuousEffect::filtered_pump(
                    NULL_OBJECT_ID,
                    ObjectFilter::creature().tokens_only().controlled_by(ControllerConstraint::You),
                    1, 0,
                    Duration::WhileControllerTurn,
                ),
                ContinuousEffect::filtered_keyword(
                    NULL_OBJECT_ID,
                    ObjectFilter::creature().tokens_only().controlled_by(ControllerConstraint::You),
                    KeywordAbility::FirstStrike,
                    Duration::WhileControllerTurn,
                ),
            ])
            .with_activated_ability(ActivatedAbilityDef {
                text: "{3}{W/P}: Create a 1/1 colorless Phyrexian Mite artifact creature token with toxic 1 and \"This token can't block.\"".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{3}{W/P}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: make_mite,
            }),
    )
}

fn make_mite(_state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    let mite = reg.interner().lookup("Mite").unwrap_or_default();
    let phyrexian = reg.interner().lookup("Phyrexian").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(phyrexian);
    subtypes.0.insert(mite);
    vec![Effect::CreateToken {
        controller: ctx.controller,
        token: TokenDefinition {
            name: reg.interner().lookup("Phyrexian Mite")
                .expect("Phyrexian Mite interned during register()"),
            colors: ColorSet::colorless(),
            types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![KeywordAbility::Toxic(1)],
            abilities: vec![],
        }
        .with_static(vec![ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            ObjectFilter::this_object(),
            Duration::WhileSourceOnBattlefield,
        )]),
    }]
}
