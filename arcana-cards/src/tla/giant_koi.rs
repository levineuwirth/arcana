// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Giant Koi — `{4}{U}{U}` 5/7 Fish.
//! Waterbend {3}: This creature can't be blocked this turn. (Waterbend is an
//! Avatar-set mechanic with no engine support — GAP.)
//! Islandcycling {2}.

use arcana_core::effects::{CyclingFor, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Giant Koi");
    let island = reg.interner_mut().intern("Island");
    let fish = reg.interner_mut().intern("Fish");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(fish);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(7)),
        // GAP: Waterbend {3} (can't-be-blocked, Avatar-set mechanic) not modeled.
        keywords: vec![KeywordAbility::typecycling(
            ManaCost::parse("{2}").expect("valid cost"),
            CyclingFor::Subtype(island),
        )],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
