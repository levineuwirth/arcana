// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ghoulish Impetus — `{2}{B}` enchantment — Aura.
//! "Enchant creature. Enchanted creature gets +1/+1, has deathtouch, and is
//!  goaded. When enchanted creature dies, return this card to the
//!  battlefield at the beginning of the next end step."
//!
//! The +1/+1, deathtouch and the goad are one static ability; the goading
//! player is this Aura's controller for as long as it is attached (CR
//! 701.15b). The host-death delayed return is not expressible — GAP.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ghoulish Impetus");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature gets +1/+1, has deathtouch, and is goaded."
    // GAP: "When enchanted creature dies, return this card to the battlefield
    // at the beginning of the next end step" — no effect returns an Aura card
    // to the battlefield with a choice of what it enchants (CR 303.4g), so
    // the delayed return is left out.
    let attached = vec![
        ContinuousEffect::attached_pt(NULL_OBJECT_ID, 1, 1, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_keyword(NULL_OBJECT_ID, KeywordAbility::Deathtouch, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_goad(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(attached)
            .with_enchant(TargetFilter::Creature),
    )
}
