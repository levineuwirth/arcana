// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Monstrous War-Leech — `{3}{B}` */* Leech Horror.
//!
//! Oracle:
//! * Kicker {U} (additional cost — GAP)
//! * As this creature enters, if it was kicked, mill four cards. (kicked
//!   condition — GAP)
//! * Monstrous War-Leech's power and toughness are each equal to the greatest
//!   mana value among cards in your graveyard. (A printed static.)
//!
//! Kicker has no cost field here and the "if it was kicked" condition has no
//! predicate; both are GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Monstrous War-Leech");
    let leech = reg.interner_mut().intern("Leech");
    let horror = reg.interner_mut().intern("Horror");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(leech);
    subtypes.0.insert(horror);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // GAP: keyword/cost — Kicker {U} has no additional-cost field.
    // GAP: ETB — "if it was kicked, mill four" has no kicked-condition predicate.
    // The printed `*`: the greatest mana value among cards in your graveyard.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star))
}

/// Power and toughness: the greatest mana value among cards in its
/// controller's graveyard.
fn star_value(s: &GameState, source: ObjectId) -> (i32, i32) {
    let you = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = s.objects.objects_in_zone(Zone::Graveyard(you))
        .filter(|o| !o.is_token)
        .map(|o| o.characteristics.mana_value())
        .max()
        .unwrap_or(0) as i32;
    (n, n)
}
