// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Primalcrux — `{G}{G}{G}{G}{G}{G}` */* Elemental with Trample.
//! "Chroma — This creature's power and toughness are each equal to the
//!  number of green mana symbols in the mana costs of permanents you
//!  control."
//!
//! Chroma-green is exactly devotion to green (CR 700.5: green mana symbols
//! among the mana costs of permanents you control), a Layer 7a self-CDA, a
//! printed static via `ContinuousEffect::self_pt_cda` over
//! `script::devotion`. PtValue::Star marks the `*/*` bones.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Primalcrux");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{G}{G}{G}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to your devotion to green (Chroma —
    // green).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        chroma_green,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

/// P/T = the number of green mana symbols among the mana costs of permanents
/// you control (devotion to green).
fn chroma_green(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = script::devotion(s, who, ColorSet::green()) as i32;
    (n, n)
}
