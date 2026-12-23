// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nameless One — `{3}{U}` */* Wizard Avatar.
//!
//! Oracle:
//! * "Nameless One's power and toughness are each equal to the number
//!   of Wizards on the battlefield." — a characteristic-defining
//!   ability; P/T are marked as `*` (PtValue::Star). Wired at Layer 7a
//!   via `ContinuousEffect::self_pt_from_match` as a printed static. The filter is uncontrolled
//!   (Wizards on the battlefield = both players' Wizards).
//! * "Morph {2}{U}." — the morph keyword with its mana cost.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nameless One");
    let wizard = reg.interner_mut().intern("Wizard");
    let avatar = reg.interner_mut().intern("Avatar");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wizard);
    subtypes.0.insert(avatar);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Morph(
            ManaCost::parse("{2}{U}").expect("valid cost"),
        )],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of Wizards on the
    // battlefield (all players — no controller constraint).
    let star = {
        let filter = ObjectFilter::permanent().with_subtype_sym(reg.interner_mut().intern("Wizard"));
        vec![ContinuousEffect::self_pt_from_match(
            NULL_OBJECT_ID,
            filter,
            Duration::WhileSourceOnBattlefield,
        )]
    };
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}
