// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dauntless Dourbark — `{3}{G}` */* green Treefolk Warrior.
//! Its power and toughness are each equal to the number of Forests you
//! control plus the number of Treefolk you control.
//! This creature has trample as long as you control another Treefolk.
//!
//! The */* is a printed static adding two counts, your Forests and your
//! Treefolk; a permanent that is both is counted in each.
//! The conditional trample grant is GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration, StarTerm};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dauntless Dourbark");
    let treefolk = reg.interner_mut().intern("Treefolk");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(treefolk);
    subtypes.0.insert(warrior);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };
    // GAP: static "has trample as long as you control another Treefolk" is a
    // conditional continuous keyword grant, not a triggered/activated ability.
    // The printed `*`: the Forests you control plus the Treefolk you control.
    let forest = reg.interner_mut().intern("Forest");
    let yours = |subtype| StarTerm::Matching(vec![ObjectFilter::permanent()
        .with_subtype_sym(subtype)
        .controlled_by(ControllerConstraint::You)]);
    let star = vec![ContinuousEffect::self_pt_from_sum(
        NULL_OBJECT_ID,
        0,
        vec![yours(forest), yours(treefolk)],
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star))
}
