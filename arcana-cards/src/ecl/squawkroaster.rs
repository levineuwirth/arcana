// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Squawkroaster — `{3}{R}` */4 Elemental. Double strike.
//! "Vivid — Squawkroaster's power is equal to the number of colors among permanents you
//! control." — wired via a printed static
//! (ContinuousEffect::self_pt_cda at Layer 7a). Only POWER is `*`, so the
//! scalar compute returns the colour count for power and the printed fixed `4`
//! toughness (the 7a SET writes both P/T).

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Squawkroaster");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::DoubleStrike],
        ..Default::default()
    };

    // Layer 7a self-CDA. Only POWER is `*` (= the number of colours among
    // permanents you control); toughness is the printed fixed `4`.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

/// Power = number of colours among permanents you control (the union of every
/// such permanent's colours, then count of colours); toughness = printed 4.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let mut union = ColorSet::new();
    for o in s.objects.objects_in_zone(Zone::Battlefield) {
        if o.controller == who {
            union.0 |= o.characteristics.colors.0;
        }
    }
    (union.len() as i32, 4)
}
