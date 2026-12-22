// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Glorious Anthem — `{1}{W}{W}` enchantment. "Creatures you control get
//! +1/+1." Canonical layer-7c printed static anthem. First printed in
//! Portal Second Age (1998).
//!
//! Implementation: a printed static continuous effect registered via
//! [`CardDefinition::with_static`] using `NULL_OBJECT_ID` and
//! [`ContinuousEffect::filtered_pump`] (`ObjectFilter::creature().controlled_by(You)`).
//! The engine repoints the source on entry before SBAs and reads the
//! enchantment's controller live, so the bonus applies immediately on
//! resolution (no ETB trigger) and follows control changes.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Glorious Anthem");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
