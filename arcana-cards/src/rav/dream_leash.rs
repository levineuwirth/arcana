// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dream Leash — `{3}{U}{U}` enchantment — Aura.
//! "Enchant permanent. You can't choose an untapped permanent as this
//!  spell's target as you cast it. You control enchanted permanent."
//!
//! "You control enchanted permanent" is a static ability: control changes as
//! the Aura is attached and goes back as it leaves, with no trigger (A1.5jm).
//! GAP: the "can't choose an untapped permanent as you cast it"
//! cast-targeting restriction has no expressible hook.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dream Leash");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        // GAP: "can't choose an untapped permanent as you cast it" — no
        // cast-targeting tap restriction hook on with_enchant.
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Permanent(ObjectFilter::permanent()))
            .with_static(vec![ContinuousEffect::attached_control(
                NULL_OBJECT_ID,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
