// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Harmonious Grovestrider — `{3}{G}{G}` */* Beast with Ward {2}.
//! "Harmonious Grovestrider's power and toughness are each equal to the
//! number of lands you control" is a characteristic-defining ability;
//! the `*/*` is recorded via `PtValue::Star` and the count-lands CDA is a Layer
//! 7a self-CDA, a printed static.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Harmonious Grovestrider");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(beast);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Ward(ManaCost::parse("{2}").expect("valid cost"))],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of lands you control.
    let star = {
        let filter = ObjectFilter::permanent()
            .with_types(TypeLine::LAND.into())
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
