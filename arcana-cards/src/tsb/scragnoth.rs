// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Scragnoth — `{4}{G}` 3/4 Beast. "This spell can't be countered."
//! "Protection from blue."
//!
//! Both abilities are static and not expressible with the available
//! triggered/activated primitives: "can't be countered" has no Effect/
//! ability shape, and Protection is not in the usable keyword surface
//! for this card class. Bones only.

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Scragnoth");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(beast);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        // GAP: "Protection from blue" — Protection is not in the usable
        // keyword surface for this card class.
        ..Default::default()
    };

    // GAP: "This spell can't be countered." — static, no expressible
    // ability shape.

    reg.register(CardDefinition::new(name, chars))
}
