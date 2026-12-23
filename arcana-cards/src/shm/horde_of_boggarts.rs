// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Horde of Boggarts — `{3}{R}` */* Goblin.
//! Menace.
//! "Horde of Boggarts's power and toughness are each equal to the
//!  number of red permanents you control."
//!
//! Menace is a base keyword. The */* CDA ("equal to the number of red
//! permanents you control") is wired at Layer 7a via
//! `ContinuousEffect::self_pt_from_match` as a printed static; `PtValue::Star`
//! is kept as the faithful `*/*` bones.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Horde of Boggarts");
    let goblin = reg.interner_mut().intern("Goblin");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(goblin);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of red permanents you control.
    let star = {
        let filter = ObjectFilter::permanent()
            .with_colors(ColorSet::red())
            .controlled_by(ControllerConstraint::You);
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
