// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Moon-Vigil Adherents — `{2}{G}{G}` 0/0 Elf Druid.
//!
//! Oracle:
//! * Trample
//! * This creature gets +1/+1 for each creature you control and each
//!   creature card in your graveyard.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Moon-Vigil Adherents");
    let elf = reg.interner_mut().intern("Elf");
    let druid = reg.interner_mut().intern("Druid");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    subtypes.0.insert(druid);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(0)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    reg.register(
        // One static ability in two parts: the board count and the graveyard
        // count. This creature counts itself on the battlefield.
        CardDefinition::new(name, chars).with_static(vec![
            ContinuousEffect::filtered_pump_per_match(
                NULL_OBJECT_ID,
                ObjectFilter::this_object(),
                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            ),
            ContinuousEffect::filtered_pump_dynamic(
                NULL_OBJECT_ID,
                ObjectFilter::this_object(),
                creature_cards_in_graveyard,
                Duration::WhileSourceOnBattlefield,
            ),
        ]),
    )
}

/// +1/+1 for each creature card in the graveyard of `source`'s controller.
fn creature_cards_in_graveyard(state: &GameState, source: ObjectId) -> (i32, i32) {
    let Some(you) = state.objects.get(source).map(|o| o.controller) else {
        return (0, 0);
    };
    let n = state
        .objects
        .objects_in_zone(Zone::Graveyard(you))
        .filter(|o| o.is_creature())
        .count() as i32;
    (n, n)
}
