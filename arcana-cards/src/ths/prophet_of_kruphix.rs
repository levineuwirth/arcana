// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Prophet of Kruphix — `{3}{G}{U}` 2/3 Human Wizard.
//! "Untap all creatures and lands you control during each other player's untap
//! step."
//! "You may cast creature spells as though they had flash."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Prophet of Kruphix");
    let human = reg.interner_mut().intern("Human");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![
                ContinuousEffect::untap_in_others_untap_step(
                    NULL_OBJECT_ID,
                    ObjectFilter::permanent()
                        .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::LAND))
                        .controlled_by(ControllerConstraint::You),
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::cast_as_though_flash(
                    NULL_OBJECT_ID,
                    ObjectFilter::creature(),
                    Duration::WhileSourceOnBattlefield,
                ),
            ]),
    )
}
