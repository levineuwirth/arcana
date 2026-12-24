// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Glen Elendra's Answer — `{2}{U}{U}` instant. "This spell can't be
//! countered. Counter all spells your opponents control and all abilities your
//! opponents control. Create a 1/1 blue and black Faerie creature token with
//! flying for each spell and ability countered this way."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Glen Elendra's Answer");
    let _ = reg.interner_mut().intern("Faerie");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        cant_be_countered: true,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "This spell can't be countered.\nCounter all spells your opponents control and \
                   all abilities your opponents control. Create a 1/1 blue and black Faerie \
                   creature token with flying for each spell and ability countered this way."
                .into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    // A spell that can't be countered stays on the stack and makes no token.
    // An ability has no characteristics here and can always be countered.
    let countered: Vec<ObjectId> = state
        .stack
        .iter()
        .filter(|e| e.controller != entry.controller)
        .filter(|e| !e.characteristics().is_some_and(|c| c.cant_be_countered))
        .map(|e| e.id)
        .collect();

    let faerie = reg.interner().lookup("Faerie").expect("interned in register");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(faerie);
    let token = TokenDefinition {
        name: faerie,
        colors: ColorSet::blue() | ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Flying],
        abilities: vec![],
    };

    let tokens = countered.len();
    let mut effects: Vec<Effect> =
        countered.into_iter().map(|id| Effect::Counter { target: id }).collect();
    effects.extend((0..tokens).map(|_| Effect::CreateToken {
        controller: entry.controller,
        token: token.clone(),
    }));
    effects
}
