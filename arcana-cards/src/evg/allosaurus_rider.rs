// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Allosaurus Rider — `{5}{G}{G}` Elf Warrior, power/toughness each equal
//! to 1 plus the number of lands you control.
//!
//! The power and toughness are a printed static. The alternative cost ("exile
//! two green cards rather than pay this spell's mana cost") is GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

// GAP: alternative cost "You may exile two green cards from your hand rather
// than pay this spell's mana cost" — no alt-cost primitive available.

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Allosaurus Rider");
    let elf = reg.interner_mut().intern("Elf");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::StarPlus(1)),
        toughness: Some(PtValue::StarPlus(1)),
        ..Default::default()
    };

    // The printed `1+*`: 1 plus the number of lands you control.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star))
}

/// Power and toughness: 1 plus the number of lands its controller controls.
fn star_value(s: &GameState, source: ObjectId) -> (i32, i32) {
    let you = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    // What is a land now: the filter reads types as the layers leave them.
    let lands = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let lands = script::count_matching(s, &lands, you) as i32;
    (1 + lands, 1 + lands)
}
