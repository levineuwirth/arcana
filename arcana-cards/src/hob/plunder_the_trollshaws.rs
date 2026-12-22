// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Plunder the Trollshaws — `{1}{U}` instant.
//! "Draw a card. If this spell was cast from a graveyard, draw two cards instead.
//! Flashback {3}{U}"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Plunder the Trollshaws");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{3}{U}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Draw a card. If this spell was cast from a graveyard, draw two cards instead.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let count = if cast_from_graveyard(state, entry) {
        2
    } else {
        1
    };
    vec![Effect::DrawCards {
        player: entry.controller,
        count,
    }]
}

/// A copy keeps the original's `cast_from_zone`, but a copy is not cast (CR
/// 707.10), so it was not cast from a graveyard.
fn cast_from_graveyard(state: &GameState, entry: &StackEntry) -> bool {
    matches!(entry.cast_from_zone, Zone::Graveyard(_))
        && !state.objects.get(entry.id).is_some_and(|o| o.is_spell_copy)
}
