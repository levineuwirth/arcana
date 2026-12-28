// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Underworld Charger — `{2}{B}` 3/3 Nightmare Horse.
//! "This creature can't block."
//! "Escape—{4}{B}, Exile three other cards from your graveyard."
//! "This creature escapes with two +1/+1 counters on it." (GAP — Escape.)
//!
//! "This creature can't block" is a printed static. Escape is not a modeled
//! KeywordAbility variant and the escape-cast mechanic (cast from graveyard
//! for an exile-cards cost, entering with two +1/+1 counters) is not
//! expressible, so the keyword line is empty and the escape clauses are
//! GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Underworld Charger");
    let nightmare = reg.interner_mut().intern("Nightmare");
    let horse = reg.interner_mut().intern("Horse");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(nightmare);
    subtypes.0.insert(horse);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    // GAP: Escape — not a modeled KeywordAbility; the escape-cast
    // mechanic (cast from graveyard, exile three other cards, enter with
    // two +1/+1 counters) is not expressible.

    // "This creature can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(cant_block),
    )
}
