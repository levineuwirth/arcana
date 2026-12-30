// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Maze Behemoth — `{5}{G}` 5/4 green Elemental with Trample.
//! "Multicolored creatures you control have trample."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Maze Behemoth");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    // "Multicolored creatures you control have trample."
    let multicolored = multicolored_creatures_you_control();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            multicolored,
            KeywordAbility::Trample,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

/// "Multicolored creatures you control": of some two colors.
fn multicolored_creatures_you_control() -> ObjectFilter {
    let colors = [
        ColorSet::white(),
        ColorSet::blue(),
        ColorSet::black(),
        ColorSet::red(),
        ColorSet::green(),
    ];
    let mut filter: Option<ObjectFilter> = None;
    for (i, one) in colors.into_iter().enumerate() {
        for &other in &colors[i + 1..] {
            filter = Some(ObjectFilter {
                or: filter.map(Box::new),
                ..ObjectFilter::creature()
                    .with_colors(one | other)
                    .controlled_by(ControllerConstraint::You)
            });
        }
    }
    filter.expect("ten pairs of colors")
}
