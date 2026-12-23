// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Broodstar — `{8}{U}{U}` */* blue Beast with Flying and Affinity for artifacts.
//!
//! "Affinity for artifacts (This spell costs {1} less to cast for each artifact
//!  you control.)
//!  Flying
//!  Broodstar's power and toughness are each equal to the number of artifacts
//!  you control."
//!
//! Flying is a base keyword. Affinity is a cost-reduction keyword with no
//! expressible variant — GAP. The characteristic-defining "power and toughness
//! each equal to the number of artifacts you control" is recorded as `*`
//! (PtValue::Star) and is a Layer 7a self-CDA, a printed static.

// GAP (keyword): Affinity for artifacts — cost reduction not expressible.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Broodstar");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(beast);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{8}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of artifacts you control.
    let star = {
        let filter = ObjectFilter::permanent()
            .with_types(TypeLine::ARTIFACT.into())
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
