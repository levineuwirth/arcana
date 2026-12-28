// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Planeswalkerificate — `{2}{R}{R}` enchantment — Aura.
//! "Enchant creature you control. Enchanted creature is a planeswalker
//! in addition to its other types. Its toughness becomes its loyalty.
//! It can't block and gains [loyalty abilities]."
//!
//! Expressible parts, as one printed static: add the Planeswalker type
//! (`attached_types`) and `attached_cant_block`. GAP: "toughness becomes its
//! loyalty" (no P/T→loyalty builder) and the granted loyalty abilities (no
//! demonstrated form for granting loyalty abilities to a host).

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Planeswalkerificate");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature is a planeswalker in addition to its other types. [...] It
    // can't block [...]"
    let restriction = vec![
        ContinuousEffect::attached_types(
            NULL_OBJECT_ID,
            TypeLine::PLANESWALKER.into(),
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "toughness becomes its loyalty" (no P/T→loyalty builder) and
    // the granted +1 / −1 / −X loyalty abilities (no host-loyalty-grant
    // form). Only the type-add and can't-block are expressed.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Permanent(
                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            )),
    )
}
