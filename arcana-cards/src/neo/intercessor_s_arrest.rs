// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Intercessor's Arrest — `{2}{W}` enchantment — Aura.
//! "Enchant permanent.
//!  Enchanted permanent can't attack, block, or crew Vehicles. Its activated
//!  abilities can't be activated unless they're mana abilities."
//!
//! Partial: the can't-attack and can't-block restrictions are a printed
//! static. The "can't crew Vehicles" clause and the "activated abilities can't
//! be activated unless they're mana abilities" restriction are not expressible
//! and are omitted.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Intercessor's Arrest");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted permanent can't attack, block, or crew Vehicles."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: "can't crew Vehicles" + "activated abilities can't be activated unless
    // they're mana abilities" restrictions
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Permanent(ObjectFilter::permanent())),
    )
}
