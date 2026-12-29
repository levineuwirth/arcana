// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Elesh Norn, Grand Cenobite — `{5}{W}{W}` 4/7 Legendary Phyrexian Praetor
//! with Vigilance.
//! "Other creatures you control get +2/+2. Creatures your opponents control get -2/-2."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Elesh Norn, Grand Cenobite");
    let phyrexian = reg.interner_mut().intern("Phyrexian");
    let praetor = reg.interner_mut().intern("Praetor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(phyrexian);
    subtypes.0.insert(praetor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(7)),
        keywords: vec![KeywordAbility::Vigilance],
        ..Default::default()
    };

    // "Other creatures you control get +2/+2."
    let others = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    // "Creatures your opponents control get -2/-2."
    let theirs = ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                others,
                2,
                2,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                theirs,
                -2,
                -2,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
