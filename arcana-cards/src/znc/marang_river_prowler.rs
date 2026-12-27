// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Marang River Prowler — `{2}{U}` 2/1 Creature — Human Rogue.
//!
//! Oracle:
//! * This creature can't block and can't be blocked.
//! * You may cast this card from your graveyard as long as you control a black
//!   or green permanent. (Static casting-permission — GAP'd.)
//!
//! The casting permission has no triggered or activated ability to decompose,
//! so it is left out.

use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Marang River Prowler");
    let human = reg.interner_mut().intern("Human");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    // GAP: "You may cast this card from your graveyard as long as you control a
    // black or green permanent." — a conditional casting permission; no
    // alternate-cast-zone mechanic in the demonstrated API.

    // "This creature can't block and can't be blocked."
    let evasive = vec![
        ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            ObjectFilter::this_object(),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::CantBeBlocked,
            Duration::WhileSourceOnBattlefield,
        ),
    ];
    reg.register(CardDefinition::new(name, chars).with_static(evasive))
}
