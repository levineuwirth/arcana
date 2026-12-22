// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cantivore — `{1}{W}{W}` */* Lhurgoyf with Vigilance.
//! P/T each equal to the number of enchantment cards in all graveyards.
//!
//! Vigilance is a base keyword. The */* is a printed static.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::ZoneKind;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cantivore");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Vigilance],
        ..Default::default()
    };

    // The printed `*`: the number of enchantment cards in all graveyards.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star))
}

/// Power and toughness: the number of enchantment cards in all graveyards.
fn star_value(s: &GameState, _source: ObjectId) -> (i32, i32) {
    let n = s.objects.objects_in_zone_kind(ZoneKind::Graveyard)
        .filter(|o| !o.is_token && o.characteristics.types.is_enchantment())
        .count() as i32;
    (n, n)
}
