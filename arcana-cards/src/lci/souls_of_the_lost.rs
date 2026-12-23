// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Souls of the Lost — `{1}{B}` */*+1 Spirit.
//! "As an additional cost to cast this spell, discard a card or sacrifice a
//!  permanent. Fathomless descent — Souls of the Lost's power is equal to the
//!  number of permanent cards in your graveyard and its toughness is equal to
//!  that number plus 1."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Souls of the Lost");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // `*/*+1` — power is a CDA (`*`), toughness is `*+1`.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::StarPlus(1)),
        ..Default::default()
    };
    // Layer 7a self-CDA: power = permanent cards in your graveyard, toughness =
    // that number plus 1.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "As an additional cost to cast this spell, discard a card or sacrifice
    // a permanent." — additional cast cost, not a triggered/activated ability and
    // not expressible on this card class.
    // Fathomless descent — power = permanent cards in your graveyard, toughness
    // = that number plus 1 — a Layer 7a self-CDA, a printed static.
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

/// Power = number of permanent cards in your graveyard; toughness = +1.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = s
        .objects
        .objects_in_zone(Zone::Graveyard(who))
        .filter(|o| o.characteristics.types.is_permanent())
        .count() as i32;
    (n, n + 1)
}
