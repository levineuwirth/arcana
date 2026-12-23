// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tidewalker — {2}{U} */* Elemental.
//! Enters with a time counter for each Island you control. Vanishing.
//! Power and toughness each equal the number of time counters on it.
//!
//! The */* CDA ("equal to the number of time counters on it") is wired at
//! Layer 7a via `ContinuousEffect::self_pt_cda` as a printed static (compute
//! reads the source's own Time
//! counters — a recursion-proof scalar). `PtValue::Star` kept as bones.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tidewalker");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        // Vanishing has no printed count ("Vanishing"); but it actually uses
        // time counters seeded per-Island, modeled as Vanishing(1) fallback.
        keywords: vec![KeywordAbility::Vanishing(1)],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        time_counter_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "enters with a time counter for each Island you control" — no
    //      enters-with-N-counters static rider expressible here.
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

/// Power and toughness each equal to the number of time counters on this.
fn time_counter_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let n = s
        .objects
        .get(source)
        .map(|o| o.count_counters(CounterKind::Time))
        .unwrap_or(0) as i32;
    (n, n)
}
