// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Terravore — `{1}{G}{G}` */* Lhurgoyf with Trample.
//!
//! Oracle:
//! * Trample.
//! * Terravore's power and toughness are each equal to the number of land
//!   cards in all graveyards. (Set at Layer 7a by a printed static —
//!   `self_pt_cda` counting land cards across every player's graveyard;
//!   symmetric `*`/`*`. No registry needed: a land is detected by its base
//!   type line.)

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::ZoneKind;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Terravore");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        land_cards_in_all_graveyards,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

fn land_cards_in_all_graveyards(s: &GameState, _source: ObjectId) -> (i32, i32) {
    let n = s
        .objects
        .objects_in_zone_kind(ZoneKind::Graveyard)
        .filter(|o| o.is_land())
        .count() as i32;
    (n, n)
}
