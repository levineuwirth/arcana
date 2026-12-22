// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Master of Etherium — `{2}{U}` */* Artifact Creature — Vedalken Wizard (U).
//! Its */* is the number of artifacts you control, a printed static. The anthem
//! for other artifact creatures is GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Master of Etherium");
    let vedalken = reg.interner_mut().intern("Vedalken");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vedalken);
    subtypes.0.insert(wizard);

    // GAP: static anthem "Other artifact creatures you control get +1/+1."

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::self_pt_from_match(
            NULL_OBJECT_ID,
            ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()).controlled_by(ControllerConstraint::You),
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
