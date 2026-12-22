// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tidings of War — `{R}` sorcery.
//! Amass Goblins 1. If this spell was cast from a graveyard, amass Goblins 3
//! instead. Flashback `{3}{R}`.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tidings of War");
    let _ = reg.interner_mut().intern("Army");
    let _ = reg.interner_mut().intern("Goblin");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{3}{R}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Amass Goblins 1. If this spell was cast from a graveyard, amass Goblins 3 instead. Flashback {3}{R}.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let count = if cast_from_graveyard(state, entry) {
        3
    } else {
        1
    };
    let army_subtype = reg.interner().lookup("Army").unwrap_or_default();
    let race_subtype = reg.interner().lookup("Goblin").unwrap_or_default();
    vec![Effect::Amass {
        controller: entry.controller,
        count,
        army_subtype,
        race_subtype,
    }]
}

/// A copy keeps the original's `cast_from_zone`, but a copy is not cast (CR
/// 707.10), so it was not cast from a graveyard.
fn cast_from_graveyard(state: &GameState, entry: &StackEntry) -> bool {
    matches!(entry.cast_from_zone, Zone::Graveyard(_))
        && !state.objects.get(entry.id).is_some_and(|o| o.is_spell_copy)
}
