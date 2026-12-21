// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Uthros Psionicist — `{2}{U}` 2/4 Jellyfish Scientist.
//! "The second spell you cast each turn costs {2} less to cast."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Uthros Psionicist");
    let jellyfish = reg.interner_mut().intern("Jellyfish");
    let scientist = reg.interner_mut().intern("Scientist");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(jellyfish);
    subtypes.0.insert(scientist);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::spell_cost_modifier(
            NULL_OBJECT_ID,
            ObjectFilter {
                custom: Some(one_spell_cast_this_turn),
                ..ObjectFilter::default()
            },
            ControllerConstraint::You,
            -2,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn one_spell_cast_this_turn(spell: &GameObject, state: &GameState) -> bool {
    script::spells_cast_this_turn(state, &ObjectFilter::new(), spell.controller) == 1
}
