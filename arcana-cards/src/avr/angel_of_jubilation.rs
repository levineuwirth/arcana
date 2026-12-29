// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Angel of Jubilation — `{1}{W}{W}{W}` 3/3 Angel with Flying.
//! "Other nonblack creatures you control get +1/+1."
//!
//! GAP: "Players can't pay life or sacrifice creatures to cast spells or
//! activate abilities." No `ContinuousEffectKind` or `CastRestriction` forbids
//! a kind of cost; the ability is left out.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Angel of Jubilation");
    let angel = reg.interner_mut().intern("Angel");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(angel);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // "Other nonblack creatures you control get +1/+1."
    let other_nonblack = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .without_colors(ColorSet::black())
        .excluding_source();
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            other_nonblack,
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
