// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tetsuko Umezawa, Fugitive — `{1}{U}` 1/3 legendary blue Human Rogue.
//! Creatures you control with power or toughness 1 or less can't be blocked.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tetsuko Umezawa, Fugitive");
    let human = reg.interner_mut().intern("Human");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_max_blockers(
            NULL_OBJECT_ID,
            ObjectFilter {
                controller: Some(ControllerConstraint::You),
                custom: Some(power_or_toughness_le_1),
                ..ObjectFilter::default()
            },
            0,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn power_or_toughness_le_1(obj: &GameObject, state: &GameState) -> bool {
    state.is_creature_now(obj.id)
        && (state.computed_power(obj.id).is_some_and(|p| p <= 1)
            || state.computed_toughness(obj.id).is_some_and(|t| t <= 1))
}
