// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nightmare — `{5}{B}` */* Nightmare Horse with Flying.
//! "Nightmare's power and toughness are each equal to the number of
//! Swamps you control."
//!
//! Flying is an engine keyword. The characteristic-defining ability
//! (CR 604.3) sets P/T to the number of Swamps you control — a Layer 7a
//! self-CDA, a printed static (`self_pt_from_match`), with P/T kept
//! as `*` (PtValue::Star) in the bones.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nightmare");
    let nightmare = reg.interner_mut().intern("Nightmare");
    let horse = reg.interner_mut().intern("Horse");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(nightmare);
    subtypes.0.insert(horse);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // */* — power and toughness are characteristic-defined (= Swamps you
        // control), a Layer 7a self-CDA, a printed static.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of Swamps you control.
    let star = {
        let filter = ObjectFilter::permanent().with_subtype_sym(reg.interner_mut().intern("Swamp"))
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
