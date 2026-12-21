// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tempest Djinn — `{U}{U}{U}` 0/4 Djinn.
//! Flying.
//! "This creature gets +1/+0 for each basic Island you control."
//!
//! Uses `ContinuousEffect::self_pt_from_match_asym` (Layer 7a, setting power
//! to the count of basic Islands you control and toughness to 4) because
//! Tempest Djinn's printed P/T is 0/4 and there is no Layer 7c self-only
//! per-match pump variant.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tempest Djinn");
    let djinn = reg.interner_mut().intern("Djinn");
    let island = reg.interner_mut().intern("Island");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(djinn);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    let basic_island_filter = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC))
        .with_subtype_sym(island)
        .controlled_by(ControllerConstraint::You);

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::self_pt_from_match_asym(
            NULL_OBJECT_ID,
            basic_island_filter,
            true,
            4,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
