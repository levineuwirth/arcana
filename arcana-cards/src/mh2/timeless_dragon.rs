// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Timeless Dragon — `{3}{W}{W}` 5/5 Dragon.
//! Flying. Plainscycling {2}.
//! Eternalize {2}{W}{W} — GAP'd: Eternalize is not in the usable
//! keyword surface and its "create a modified copy as a sorcery from
//! graveyard" body is not expressible here.

use arcana_core::effects::{CyclingFor, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Timeless Dragon");
    let plains = reg.interner_mut().intern("Plains");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dragon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![
            KeywordAbility::Flying,
            KeywordAbility::typecycling(
                ManaCost::parse("{2}").expect("valid cost"),
                CyclingFor::Subtype(plains),
            ),
        ],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
