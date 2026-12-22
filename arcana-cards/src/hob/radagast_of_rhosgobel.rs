// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Radagast of Rhosgobel — `{2}{G}{G}` 2/5 Legendary Avatar Wizard.
//! "The first creature spell you cast each turn costs {2} less to cast and can
//! be cast as though it had flash."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Radagast of Rhosgobel");
    let avatar = reg.interner_mut().intern("Avatar");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(avatar);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };

    let first_creature_filter = ObjectFilter {
        types: Some(TypeLine::CREATURE.into()),
        custom: Some(no_creature_spell_cast_this_turn),
        ..ObjectFilter::default()
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::spell_cost_modifier(
            NULL_OBJECT_ID,
            first_creature_filter.clone(),
            ControllerConstraint::You,
            -2,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::cast_as_though_flash(
            NULL_OBJECT_ID,
            first_creature_filter,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn no_creature_spell_cast_this_turn(spell: &GameObject, state: &GameState) -> bool {
    script::spells_cast_this_turn(state, &ObjectFilter::creature(), spell.controller) == 0
}
