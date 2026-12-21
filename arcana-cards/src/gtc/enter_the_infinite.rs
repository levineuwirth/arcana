// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Enter the Infinite — `{8}{U}{U}{U}{U}` sorcery. "Draw cards equal
//! to the number of cards in your library, then put a card from your
//! hand on top of your library. You have no maximum hand size until
//! your next turn." We draw library_size cards; the hand-size and
//! top-of-library placement are GAPs.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Enter the Infinite");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{8}{U}{U}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Draw cards equal to the number of cards in your library, then put a card from your hand on top of your library. You have no maximum hand size until your next turn.".into(),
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
    let n = script::library_size(state, entry.controller);
    // GAP: 'then put a card from your hand on top of your library' and
    // 'no maximum hand size' aren't in the catalog.
    vec![Effect::DrawCards { player: entry.controller, count: n }]
}
