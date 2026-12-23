// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rusting Golem — `{4}` */* Artifact Creature — Golem.
//! Fading 5 (enters with five fade counters; at the beginning of your
//! upkeep, remove a fade counter, else sacrifice). Synthesized from the
//! Fading keyword by the engine.
//! Rusting Golem's power and toughness are each equal to the number of
//! fade counters on it. (CDA — recorded as */* via PtValue::Star, wired at
//! Layer 7a via a `self_pt_cda` as a printed static.)

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rusting Golem");
    let golem = reg.interner_mut().intern("Golem");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(golem);

    // CDA "power and toughness each equal to the number of fade counters on
    // it" — recorded as */* via PtValue::Star, wired at Layer 7a by the printed static.
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Fading(5)],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

// P/T each equal to the number of fade counters on this creature.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let n = s
        .objects
        .get(source)
        .map(|o| o.count_counters(CounterKind::Fade))
        .unwrap_or(0) as i32;
    (n, n)
}
