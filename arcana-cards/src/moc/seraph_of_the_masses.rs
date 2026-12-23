// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Seraph of the Masses — `{5}{W}{W}` */* Angel with Flying.
//!
//! Oracle: "Convoke. Flying. Seraph of the Masses's power and toughness are
//! each equal to the number of creatures you control."
//!
//! Flying is a base keyword. Convoke is not in the available keyword surface,
//! so it is omitted (GAP). The CDA (P/T = creatures you control) is wired at
//! Layer 7a via a printed-static self_pt_from_match (symmetric); bones
//! are `*/*` (PtValue::Star).

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Seraph of the Masses");
    let angel = reg.interner_mut().intern("Angel");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(angel);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // */* — CDA "P/T equal to creatures you control" wired below.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        // GAP: Convoke is not in the available keyword surface; omitted.
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of creatures you control.
    let star = {
        let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
        vec![ContinuousEffect::self_pt_from_match(
            NULL_OBJECT_ID,
            filter,
            Duration::WhileSourceOnBattlefield,
        )]
    };
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}
