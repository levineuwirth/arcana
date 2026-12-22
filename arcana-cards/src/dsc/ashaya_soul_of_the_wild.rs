// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ashaya, Soul of the Wild — `{3}{G}{G}` Legendary Elemental, */*.
//! "Ashaya's power and toughness are each equal to the number of lands
//! you control." (a characteristic-defining ability, a printed static.)
//! "Nontoken creatures you control are Forest lands in addition to their
//! other types." (a static type-changing ability — GAP'd; the count of
//! lands takes those creatures in, Ashaya among them.)

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ashaya, Soul of the Wild");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // GAP: "Nontoken creatures you control are Forest lands in addition to
    // their other types" — static type-granting continuous ability.
    // The printed `*`: the number of lands you control.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star))
}

/// Power and toughness: the number of lands its controller controls. Ashaya
/// makes that player's nontoken creatures Forest lands, itself among them; that
/// ability is not registered, so they are counted here.
fn star_value(s: &GameState, source: ObjectId) -> (i32, i32) {
    let you = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    // What is a land or a creature now: the filters read types as the layers
    // leave them. A land creature is one permanent.
    let lands = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let creatures = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let mut counted = script::ids_matching(s, &lands, you);
    for id in script::ids_matching(s, &creatures, you) {
        let token = s.objects.get(id).is_some_and(|o| o.is_token);
        if !token && !counted.contains(&id) {
            counted.push(id);
        }
    }
    let n = counted.len() as i32;
    (n, n)
}
