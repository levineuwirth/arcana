// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tarmogoyf — `{1}{G}` Creature — Lhurgoyf. Printed P/T is `*/1+*`, where `*`
//! is the number of card types among all graveyards (a characteristic-defining
//! ability, CR 604.3 / Layer 7a), a printed static. Until 2026-12 this file
//! registered a fixed 4/5; results from before then used that body.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::ZoneKind;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tarmogoyf");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::StarPlus(1)),
        ..Default::default()
    };
    // The printed `*`: the number of card types among cards in all graveyards.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star))
}

/// Power: the number of card types among cards in all graveyards. Toughness:
/// that number plus 1.
fn star_value(s: &GameState, _source: ObjectId) -> (i32, i32) {
    // Kindred is a card type too (CR 300.1); a token is not a card (CR 111.6).
    let mut seen: u16 = 0;
    for o in s.objects.objects_in_zone_kind(ZoneKind::Graveyard).filter(|o| !o.is_token) {
        seen |= o.characteristics.types.0;
    }
    let n = TypeLine(seen).card_type_count() as i32;
    (n, n + 1)
}
