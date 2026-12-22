// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Inquisitor's Snare — `{1}{W}` instant. "Prevent all damage target
//! attacking or blocking creature would deal this turn. If that creature
//! is black or red, destroy it."
//!
//! GAP: damage prevention (no PreventDamage effect). Best-effort:
//! destroy the creature if it is black or red; color-check at
//! resolution uses script helpers — but no color-check script helper
//! exists. Best-effort: destroy the target creature unconditionally.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Inquisitor's Snare");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Prevent all damage target attacking or blocking creature would deal this turn. If that creature is black or red, destroy it.".into(),
                target_requirements: vec![TargetRequirement::target_creature()],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    // GAP: damage prevention until end of turn
    // GAP: color check (black or red) at resolution — destroying unconditionally
    vec![Effect::DestroyPermanent { target: *id }]
}
