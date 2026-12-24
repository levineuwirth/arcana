// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tiger-Dillo — `{1}{R}` 4/3 Cat Armadillo.
//! "This creature can't attack or block unless you control another creature
//! with power 4 or greater."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tiger-Dillo");
    let cat = reg.interner_mut().intern("Cat");
    let armadillo = reg.interner_mut().intern("Armadillo");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(cat);
    subtypes.0.insert(armadillo);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    let alone = ObjectFilter {
        custom: Some(controller_has_no_other_power_four),
        ..ObjectFilter::this_object()
    };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_cant_attack(
            NULL_OBJECT_ID,
            alone.clone(),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            alone,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

/// The restrictions are read as attackers and blockers are declared, outside
/// the layers, so the other creatures' powers are the current ones.
fn controller_has_no_other_power_four(dillo: &GameObject, state: &GameState) -> bool {
    !state.objects.objects_in_zone(Zone::Battlefield).any(|o| {
        o.id != dillo.id
            && o.controller == dillo.controller
            && state.is_creature_now(o.id)
            && state.computed_power(o.id).is_some_and(|power| power >= 4)
    })
}
