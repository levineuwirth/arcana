// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Magnanimous Magistrate — `{5}{W}` 3/4 Creature — Human Advisor (white).
//!
//! * "This creature enters with five reprieve counters on it."
//! * "Whenever another nontoken creature you control dies, if its mana value
//!   was 1 or greater, you may remove that many reprieve counters from this
//!   creature. If you do, return that card to the battlefield under its
//!   owner's control." — the "remove that-many (= the dead creature's mana
//!   value) reprieve counters, then return THAT card" chain requires a
//!   dynamic counter cost tied to a may-gate and a per-card reanimation of
//!   the specific dying card; not expressible. GAP'd.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Magnanimous Magistrate");
    let human = reg.interner_mut().intern("Human");
    let advisor = reg.interner_mut().intern("Advisor");
    reg.interner_mut().intern("reprieve");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(advisor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![],
        ..Default::default()
    };

    let enters_with = CounterKind::Named(reg.interner_mut().intern("reprieve"));
    // GAP: the death-triggered "remove that-many reprieve counters, then
    // return that card" chain (dynamic counter cost + per-card reanimation).
    reg.register(CardDefinition::new(name, chars)
        .with_enters_with(EntersWithSpec::Counters { kind: enters_with, count: 5 }))
}
