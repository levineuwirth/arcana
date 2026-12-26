// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Carry Away — `{U}{U}` enchantment — Aura.
//! "Enchant Equipment. When this Aura enters, unattach enchanted
//!  Equipment. You control enchanted Equipment."
//!
//! "You control enchanted Equipment" is a static ability: control changes as
//! the Aura is attached and goes back as it leaves, with no trigger (A1.5jm).
//! The enchant target is widened to an artifact (Equipment is an artifact
//! subtype; ObjectFilter has no Equipment subtype constructor here).
//! GAP: the ETB "unattach enchanted Equipment" rider has no Detach/Unattach
//! Effect.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Carry Away");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        // NOTE: "enchant Equipment" widened to any artifact
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Permanent(
                ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
            ))
            .with_static(vec![ContinuousEffect::attached_control(
                NULL_OBJECT_ID,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
