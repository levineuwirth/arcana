// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Madcap Experiment — `{3}{R}` sorcery. "Reveal cards from the top of
//! your library until you reveal an artifact card. Put that card onto
//! the battlefield and the rest on the bottom of your library in a
//! random order. Madcap Experiment deals damage to you equal to the
//! number of cards revealed this way."
//!
//! The reveal-until-artifact, put-onto-battlefield, rest-to-bottom
//! portion is expressed with `Effect::RevealUntil`. The self-damage
//! "equal to the number of cards revealed this way" cannot be expressed
//! — that count is determined during the reveal at resolution and no
//! `script::*` helper exposes it, so a literal would be materially
//! wrong.

use arcana_core::effects::{DigRest, Effect, RevealDest};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Madcap Experiment");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Reveal cards from the top of your library until you reveal an artifact card. Put that card onto the battlefield and the rest on the bottom of your library in a random order. Madcap Experiment deals damage to you equal to the number of cards revealed this way.".into(),
                target_requirements: vec![],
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
    // GAP: self-damage equal to the number of cards revealed this way
    // is not expressible — that count is determined during the reveal
    // and no script helper exposes it.
    vec![Effect::RevealUntil {
        player: entry.controller,
        filter: ObjectFilter::new().with_types(TypeLine::ARTIFACT.into()),
        found_dest: RevealDest::Battlefield,
        rest: DigRest::BottomRandom,
        max_reveal: None,
    }]
}
