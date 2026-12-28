// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Desert's Hold — `{2}{W}` enchantment — Aura.
//! "Enchant creature. When this Aura enters, if you control a Desert or
//! there is a Desert card in your graveyard, you gain 3 life. Enchanted
//! creature can't attack or block, and its activated abilities can't be
//! activated."
//!
//! The restriction is a printed static of `attached_cant_attack` +
//! `attached_cant_block`.
//! GAP: the conditional "gain 3 life if you control/have a Desert" — the
//! intervening-if predicate would need a named-subtype (Desert) test
//! across battlefield AND graveyard, which the listed `conditions::`
//! helpers don't cover. GAP: "activated abilities can't be activated"
//! has no demonstrated attached builder.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Desert's Hold");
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
    // "Enchanted creature can't attack or block, and its activated abilities
    // can't be activated."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: conditional "gain 3 life if you control/have a Desert"
    // (named-subtype test across battlefield+graveyard not in the listed
    // condition helpers). GAP: "activated abilities can't be activated".
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
