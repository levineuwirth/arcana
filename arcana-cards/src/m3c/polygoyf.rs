// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Polygoyf — `{2}{G}` */1+* Lhurgoyf with Trample.
//!
//! Oracle:
//! * Trample — keyword. (Scryfall also lists `Myriad`; it is not a
//!   supported `KeywordAbility` and its attack-trigger token-copy fan-out
//!   is not expressible, so it is GAP'd.)
//! * Polygoyf's power is equal to the number of card types among cards in
//!   all graveyards and its toughness is equal to that number plus 1. — a
//!   characteristic-defining ability, wired at Layer 7a via a printed-static
//!   self_pt_cda: the compute ORs the TypeLine bits of
//!   every card in every graveyard and counts the distinct card-type bits
//!   `n`, setting base P/T to `(n, n + 1)`.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::ZoneKind;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Polygoyf");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // CDA — power = card types among all graveyards, toughness = +1 —
        // resolved at Layer 7a by the printed static.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::StarPlus(1)),
        keywords: vec![KeywordAbility::Trample],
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

// Power = number of card types among cards in all graveyards;
// toughness = that number plus 1.
fn cda_pt(s: &GameState, _source: ObjectId) -> (i32, i32) {
    // Kindred is a card type too (CR 300.1); a token is not a card (CR 111.6).
    let mut seen: u16 = 0;
    for o in s.objects.objects_in_zone_kind(ZoneKind::Graveyard).filter(|o| !o.is_token) {
        seen |= o.characteristics.types.0;
    }
    let n = TypeLine(seen).card_type_count() as i32;
    (n, n + 1)
}
