// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mystical Teachings — `{3}{U}` instant, "Search your library for an instant
//! card or a card with flash, reveal it, put it into your hand, then shuffle.
//! Flashback {5}{B}."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mystical Teachings");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{5}{B}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for an instant card or a card with flash, reveal it, put it into your hand, then shuffle.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn is_instant_or_has_flash(obj: &GameObject, _state: &GameState) -> bool {
    obj.characteristics.types.is_instant()
        || obj.characteristics.keywords.contains(&KeywordAbility::Flash)
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter {
        custom: Some(is_instant_or_has_flash),
        ..ObjectFilter::default()
    };
    vec![Effect::TutorToHand {
        player: entry.controller,
        filter,
        reveal: true,
    }]
}
