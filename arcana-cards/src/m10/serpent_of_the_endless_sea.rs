// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Serpent of the Endless Sea — `{4}{U}` */* Serpent.
//! "Serpent of the Endless Sea's power and toughness are each equal to the
//!  number of Islands you control.
//!  This creature can't attack unless defending player controls an Island."
//!
//! P/T is a characteristic-defining ability (= Islands you control), wired at
//! Layer 7a via a printed-static self_pt_from_match.
//! GAP: "can't attack unless defending player controls an Island" is a static
//! attack restriction with no triggered/activated expression.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Serpent of the Endless Sea");
    let serpent = reg.interner_mut().intern("Serpent");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(serpent);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of Islands you control.
    let star = {
        let filter = ObjectFilter::permanent().with_subtype_sym(reg.interner_mut().intern("Island"))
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
