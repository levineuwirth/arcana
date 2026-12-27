// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vile Manifestation — `{1}{B}` 0/4 Horror (B).
//! This creature gets +1/+0 for each card with cycling in your graveyard.
//! Cycling {2}.

use arcana_core::effects::{KeywordAbility, KeywordKind};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vile Manifestation");
    let horror = reg.interner_mut().intern("Horror");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horror);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Cycling(ManaCost::parse("{2}").expect("valid cost"))],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump_dynamic(
            NULL_OBJECT_ID,
            ObjectFilter::this_object(),
            cards_with_cycling_in_your_graveyard,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

/// +1/+0 for each card with cycling in the graveyard of `source`'s controller.
fn cards_with_cycling_in_your_graveyard(s: &GameState, source: ObjectId) -> (i32, i32) {
    let Some(who) = s.objects.get(source).map(|o| o.controller) else { return (0, 0) };
    let n = s
        .objects
        .objects_in_zone(Zone::Graveyard(who))
        .filter(|o| o.characteristics.keywords.iter().any(|k| KeywordKind::Cycling.includes(k)))
        .count() as i32;
    (n, 0)
}
