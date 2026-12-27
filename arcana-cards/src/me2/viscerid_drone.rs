// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Viscerid Drone — `{1}{U}` 1/2 Homarid Drone.
//!
//! {T}, Sacrifice a creature and a Swamp: Destroy target nonartifact
//!   creature. It can't be regenerated.
//! {T}, Sacrifice a creature and a snow Swamp: Destroy target
//!   creature. It can't be regenerated.
//!
//! GAP: both abilities are left out. "A creature and a Swamp" is two permanents
//! of different descriptions, and `ActivationCost` charges one description.

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Viscerid Drone");
    let homarid = reg.interner_mut().intern("Homarid");
    let drone = reg.interner_mut().intern("Drone");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(homarid);
    subtypes.0.insert(drone);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
