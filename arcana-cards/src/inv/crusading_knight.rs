// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Crusading Knight — `{2}{W}{W}` 2/2 Human Knight.
//!
//! Oracle:
//! * Protection from black
//! * This creature gets +1/+1 for each Swamp your opponents control.
//!
//! Protection from black is a keyword. The pump is a printed static
//! `filtered_pump_per_match` on itself, counting your opponents' Swamps.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Crusading Knight");
    let human = reg.interner_mut().intern("Human");
    let knight = reg.interner_mut().intern("Knight");
    let swamp = reg.interner_mut().intern("Swamp");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(knight);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Protection(ProtectionQuality::Color(Color::Black))],
        ..Default::default()
    };

    // "This creature gets +1/+1 for each Swamp your opponents control."
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump_per_match(
            NULL_OBJECT_ID,
            ObjectFilter::this_object(),
            ObjectFilter::permanent()
                .with_subtype_sym(swamp)
                .controlled_by(ControllerConstraint::Opponent),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
