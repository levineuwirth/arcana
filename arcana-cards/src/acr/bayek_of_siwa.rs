// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bayek of Siwa — `{3}{R}{W}` 3/4 Legendary Creature — Human Assassin.
//! Double strike.
//! During your turn, other historic creatures you control have double strike.
//! (Artifacts, legendaries, and Sagas are historic. The parts of one static
//! ability reach the same creatures, so each has its own.)
//! Disguise {1}{R}{W} — face-down/disguise casting is not expressible with the usable
//! keyword surface (GAP).

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bayek of Siwa");
    let human = reg.interner_mut().intern("Human");
    let assassin = reg.interner_mut().intern("Assassin");
    let saga = reg.interner_mut().intern("Saga");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(assassin);

    // GAP: Disguise {1}{R}{W} — face-down disguise casting not expressible.

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::DoubleStrike],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_types(TypeLine(TypeLine::CREATURE | TypeLine::ARTIFACT)).controlled_by(ControllerConstraint::You).excluding_source(),
            KeywordAbility::DoubleStrike,
            Duration::WhileControllerTurn,
        ),
    ]).with_static(vec![
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY)).controlled_by(ControllerConstraint::You).excluding_source(),
            KeywordAbility::DoubleStrike,
            Duration::WhileControllerTurn,
        ),
    ]).with_static(vec![
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            ObjectFilter::creature().with_subtypes_any(vec![saga]).controlled_by(ControllerConstraint::You).excluding_source(),
            KeywordAbility::DoubleStrike,
            Duration::WhileControllerTurn,
        ),
    ]))
}
