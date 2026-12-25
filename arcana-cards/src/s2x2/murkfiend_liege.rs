// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Murkfiend Liege — `{2}{G/U}{G/U}{G/U}` 4/4 Creature — Horror.
//!
//! Oracle:
//! * Other green creatures you control get +1/+1.
//! * Other blue creatures you control get +1/+1.
//! * Untap all green and/or blue creatures you control during each other
//!   player's untap step.
//!
//! "Green and/or blue" is a color OR, and `with_colors` requires all the colors
//! listed, so the untap static has a part for green and a part for blue.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Murkfiend Liege");
    let horror = reg.interner_mut().intern("Horror");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horror);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G/U}{G/U}{G/U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                ObjectFilter::creature()
                    .with_colors(ColorSet::green())
                    .controlled_by(ControllerConstraint::You)
                    .excluding_source(),
                1, 1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                ObjectFilter::creature()
                    .with_colors(ColorSet::blue())
                    .controlled_by(ControllerConstraint::You)
                    .excluding_source(),
                1, 1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![
                ContinuousEffect::untap_in_others_untap_step(
                    NULL_OBJECT_ID,
                    ObjectFilter::creature()
                        .with_colors(ColorSet::green())
                        .controlled_by(ControllerConstraint::You),
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::untap_in_others_untap_step(
                    NULL_OBJECT_ID,
                    ObjectFilter::creature()
                        .with_colors(ColorSet::blue())
                        .controlled_by(ControllerConstraint::You),
                    Duration::WhileSourceOnBattlefield,
                ),
            ]),
    )
}
