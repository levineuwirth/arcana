// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Scrapheap Scrounger — `{2}` 3/2 Artifact Creature — Construct.
//! "This creature can't block."
//! "{1}{B}, Exile another creature card from your graveyard: Return this card
//!  from your graveyard to the battlefield."
//!
//! The recursion
//! ability's cost includes "exile another creature card from your graveyard",
//! which is not a representable ActivationCost field (only discard_other /
//! sacrifice_other / exile_self exist — no exile-other-from-graveyard cost), so
//! the activated ability is GAP'd to avoid emitting a free recursion engine.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::mana::ManaCost;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Scrapheap Scrounger");
    let construct = reg.interner_mut().intern("Construct");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(construct);

    // GAP: "{1}{B}, Exile another creature card from your graveyard: Return this
    // card from your graveyard to the battlefield." — the exile-other-from-
    // graveyard activation cost is not a representable ActivationCost field.

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    // "This creature can't block."
    let cant_block = vec![ContinuousEffect::filtered_cant_block(
        NULL_OBJECT_ID,
        ObjectFilter::this_object(),
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(cant_block))
}
