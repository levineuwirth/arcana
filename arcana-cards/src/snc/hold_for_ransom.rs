// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hold for Ransom — `{1}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block and has
//!  \"{7}: Hold for Ransom's controller sacrifices it and draws a card.
//!  Activate only as a sorcery.\""
//!
//! Restriction Aura: the can't-attack / can't-block pair is a printed static
//! (mirrors Pacifism). GAP: the granted "{7}: sacrifice this creature and draw
//! a card; sorcery speed" — sacrificing a SPECIFIC object (the host) is not
//! expressible (Effect::Sacrifice is filter + count only), and the controller
//! wording / sorcery-speed gate add no expressible primitive.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hold for Ransom");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't attack or block and has "{7}: Hold for Ransom's
    // controller sacrifices it and draws a card. Activate only as a sorcery.""
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    // GAP: granted "{7}: sacrifice this creature and draw a card; sorcery
    // speed" — sacrificing the specific host object is not expressible.
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature),
    )
}
