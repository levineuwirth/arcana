// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Test of Talents — `{1}{U}` instant. "Counter target instant or
//! sorcery spell. Search its controller's graveyard, hand, and library
//! for any number of cards with the same name as that spell and exile
//! them. That player shuffles, then draws a card for each card exiled
//! from their hand this way."
//!
//! Only the counter clause is expressible. The name-matched
//! multi-zone exile, shuffle, and conditional per-exiled-from-hand draw
//! have no engine primitive.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Test of Talents");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Counter target instant or sorcery spell. Search its \
                   controller's graveyard, hand, and library for any number \
                   of cards with the same name as that spell and exile them. \
                   That player shuffles, then draws a card for each card \
                   exiled from their hand this way."
                .into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Spell(
                    ObjectFilter::new()
                        .with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY)),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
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
    let stack_id = match target {
        TargetChoice::Object(id) => *id,
        _ => return Vec::new(),
    };
    // GAP: no primitive for "search graveyard, hand, and library for cards
    // with the same name as a given spell, exile them, shuffle, then draw a
    // card per card exiled from hand". Only the counter is expressible.
    vec![Effect::Counter { target: stack_id }]
}
