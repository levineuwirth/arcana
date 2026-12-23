// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Drove of Elves — `{3}{G}` */* Elf with Hexproof.
//!
//! Oracle:
//! * Hexproof — keyword.
//! * Drove of Elves's power and toughness are each equal to the number of
//!   green permanents you control. — a characteristic-defining ability,
//!   set at Layer 7a by a printed static over green permanents you
//!   control; the `*/*` bones stay `PtValue::Star`.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Drove of Elves");
    let elf = reg.interner_mut().intern("Elf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // CDA — P/T = number of green permanents you control, set at Layer 7a
        // by a printed static below.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Hexproof],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = {
        let filter = ObjectFilter::permanent()
            .with_colors(ColorSet::green())
            .controlled_by(ControllerConstraint::You);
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
