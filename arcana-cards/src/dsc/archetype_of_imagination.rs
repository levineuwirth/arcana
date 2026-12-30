// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Archetype of Imagination — `{4}{U}{U}` 3/2 blue Enchantment Creature —
//! Human Wizard.
//!
//! Oracle:
//! * Creatures you control have flying.
//! * Creatures your opponents control lose flying and can't have or gain
//!   flying.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Archetype of Imagination");
    let human = reg.interner_mut().intern("Human");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    // GAP: "can't have or gain flying". An effect that starts later still gives it
    // to them; the engine has no way to forbid a keyword.

    // "Creatures you control have flying."
    let yours = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    // "Creatures your opponents control lose flying."
    let theirs = ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                yours,
                KeywordAbility::Flying,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(vec![ContinuousEffect::filtered_remove_keyword(
                NULL_OBJECT_ID,
                theirs,
                KeywordAbility::Flying,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
