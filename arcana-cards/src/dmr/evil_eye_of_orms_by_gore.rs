// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Evil Eye of Orms-by-Gore — `{4}{B}` 3/6 Eye.
//! "Non-Eye creatures you control can't attack" is a printed static.
//!   GAP: "This creature can't be blocked except by Walls" — conditional
//!        unblockable static (Effect::CantBeBlocked is unconditional only).

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, ControllerConstraint};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Evil Eye of Orms-by-Gore");
    let eye = reg.interner_mut().intern("Eye");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(eye);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(6)),
        ..Default::default()
    };

    // "Non-Eye creatures you control can't attack."
    let restriction = vec![ContinuousEffect::filtered_cant_attack(
        NULL_OBJECT_ID,
        ObjectFilter::creature().controlled_by(ControllerConstraint::You).without_subtype_sym(eye),
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(restriction))
}
