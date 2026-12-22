// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Towering Gibbon — `{3}{G}` */4 Ape with Reach.
//! "Towering Gibbon's power is equal to the greatest mana value among creatures
//! you control."
//!
//! The `*` is a printed static.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Towering Gibbon");
    let ape = reg.interner_mut().intern("Ape");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(ape);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Reach],
        ..Default::default()
    };

    // The printed `*`: the greatest mana value among creatures you control.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star))
}

/// Power: the greatest mana value among creatures you control. Toughness 4.
fn star_value(s: &GameState, source: ObjectId) -> (i32, i32) {
    let you = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    // What is a creature now: the filter reads types as the layers leave them.
    let creatures = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let greatest = script::ids_matching(s, &creatures, you).into_iter()
        .filter_map(|id| s.objects.get(id))
        .map(|o| o.characteristics.mana_value())
        .max()
        .unwrap_or(0);
    (greatest as i32, 4)
}
