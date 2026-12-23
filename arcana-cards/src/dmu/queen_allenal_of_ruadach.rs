// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Queen Allenal of Ruadach — `{G}{W}{W}` */* Legendary Elf Noble.
//! Queen Allenal of Ruadach's power and toughness are each equal to the
//! number of creatures you control.
//! If one or more creature tokens would be created under your control,
//! those tokens plus a 1/1 white Soldier creature token are created
//! instead.
//!
//!  * The CDA "power and toughness equal to the number of creatures you
//!    control" is wired via a printed static
//!    (ContinuousEffect::self_pt_from_match at Layer 7a).
//!  * GAP: the token-creation replacement ("those tokens plus a Soldier are
//!    created instead") has no available replacement primitive.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Queen Allenal of Ruadach");
    let elf = reg.interner_mut().intern("Elf");
    let noble = reg.interner_mut().intern("Noble");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    subtypes.0.insert(noble);

    // GAP: creature-token-creation replacement (extra 1/1 Soldier).
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{W}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to the number of creatures you control.
    let star = {
        let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
        vec![ContinuousEffect::self_pt_from_match(
            NULL_OBJECT_ID,
            filter,
            Duration::WhileSourceOnBattlefield,
        )]
    };
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}
