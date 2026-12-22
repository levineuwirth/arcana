// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cosmogoyf — `{B}{G}` */1+* Elemental Lhurgoyf.
//! "Cosmogoyf's power is equal to the number of cards you own in exile and its
//! toughness is equal to that number plus 1."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cosmogoyf");
    let elemental = reg.interner_mut().intern("Elemental");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);
    subtypes.0.insert(lhurgoyf);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::StarPlus(1)),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::self_pt_cda(
            NULL_OBJECT_ID,
            cosmogoyf_pt,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn cosmogoyf_pt(state: &GameState, source: ObjectId) -> (i32, i32) {
    let Some(controller) = state.objects.get(source).map(|o| o.controller) else {
        return (0, 1);
    };
    let count = state
        .objects
        .objects_in_zone(Zone::Exile)
        .filter(|o| o.owner == controller && !o.is_token)
        .count() as i32;
    (count, count + 1)
}
