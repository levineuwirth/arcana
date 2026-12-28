// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Phantom Centaur — `{2}{G}{G}` 2/0 Centaur Spirit.
//! "Protection from black."
//! "This creature enters with three +1/+1 counters on it."
//! "If damage would be dealt to this creature, prevent that damage. Remove a
//!  +1/+1 counter from this creature."
//!
//! Protection from black is a keyword and the counters are
//! `EntersWithSpec::Counters`. The prevention line is left out: see the note
//! in `register`.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, Color, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Phantom Centaur");
    let centaur = reg.interner_mut().intern("Centaur");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(centaur);
    subtypes.0.insert(spirit);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(0)),
        keywords: vec![KeywordAbility::Protection(ProtectionQuality::Color(Color::Black))],
        ..Default::default()
    };

    // GAP: "If damage would be dealt to this creature, prevent that damage.
    // Remove a +1/+1 counter from this creature." — no replacement effect
    // prevents damage to its source and then removes a counter from it.
    reg.register(CardDefinition::new(name, chars).with_enters_with(EntersWithSpec::Counters {
        kind: CounterKind::PlusOnePlusOne,
        count: 3,
    }))
}
