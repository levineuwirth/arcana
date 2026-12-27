// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Valley Rannet — `{4}{R}{G}` 6/3 Beast.
//! Mountaincycling {2}, forestcycling {2}.

use arcana_core::effects::{CyclingFor, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Valley Rannet");
    let mountain = reg.interner_mut().intern("Mountain");
    let forest = reg.interner_mut().intern("Forest");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(beast);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}{G}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![
            KeywordAbility::typecycling(
                ManaCost::parse("{2}").expect("valid cost"),
                CyclingFor::Subtype(mountain),
            ),
            KeywordAbility::typecycling(
                ManaCost::parse("{2}").expect("valid cost"),
                CyclingFor::Subtype(forest),
            ),
        ],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
