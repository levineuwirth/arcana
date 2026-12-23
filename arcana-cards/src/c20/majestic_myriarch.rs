// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Majestic Myriarch — `{4}{G}` */* Chimera (G).
//!
//! Oracle:
//! * Majestic Myriarch's power and toughness are each equal to twice the
//!   number of creatures you control — a characteristic-defining ability wired
//!   at Layer 7a via a printed-static `self_pt_cda`. Both `*` axes
//!   resolve to `2 × (creatures you control)`. (`self_pt_from_match` counts a
//!   filter 1:1 and so cannot express the ×2 multiplier — `self_pt_cda` reads
//!   the live battlefield and doubles the count.)
//! * GAP: "At the beginning of each combat, this creature gains flying … if you
//!   control a creature with flying. The same is true for first strike, …,
//!   vigilance." — each grant must be gated on "you control a creature with
//!   <that keyword>"; expressing the per-keyword conditional grant set is
//!   outside the demonstrated trigger/effect surface, so the begin-combat
//!   ability is GAP'd whole.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Majestic Myriarch");
    let chimera = reg.interner_mut().intern("Chimera");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(chimera);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // `*/*` — both axes are a CDA: twice the number of creatures you
        // control. Resolved at Layer 7a by the printed static.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to twice the number of creatures you
    // control.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

/// P/T = twice the number of creatures you control.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == who && o.characteristics.types.is_creature())
        .count() as i32;
    (2 * n, 2 * n)
}
