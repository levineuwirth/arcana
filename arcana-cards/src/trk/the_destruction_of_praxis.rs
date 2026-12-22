// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Destruction of Praxis — `{3}{B}{B}` sorcery.
//!
//! Strange new worlds — All creatures get -X/-X until end of turn, where X is
//! the number of differently named lands you control. If X is 6 or more,
//! create two 2/1 red Klingon Warrior creature tokens with haste.

use std::collections::HashSet;

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Destruction of Praxis");
    let _token_name = reg.interner_mut().intern("Klingon Warrior");
    let _klingon = reg.interner_mut().intern("Klingon");
    let _warrior = reg.interner_mut().intern("Warrior");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Strange new worlds — All creatures get -X/-X until end of turn, where X is the \
                   number of differently named lands you control. If X is 6 or more, create two \
                   2/1 red Klingon Warrior creature tokens with haste."
                .into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn count_differently_named_lands(state: &GameState, you: PlayerId) -> u32 {
    let land_filter = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let mut names = HashSet::new();
    for id in script::ids_matching(state, &land_filter, you) {
        if let Some(view) = state.characteristics_view(id) {
            if view.name != 0 {
                names.insert(view.name);
            }
        }
    }
    names.len() as u32
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let x = count_differently_named_lands(state, entry.controller);
    let mut effects = Vec::new();
    if x > 0 {
        let creatures = script::ids_matching(state, &ObjectFilter::creature(), entry.controller);
        if !creatures.is_empty() {
            let neg = -(x as i32);
            effects.push(Effect::ForEach {
                targets: creatures,
                effect: Box::new(Effect::Pump {
                    target: NULL_OBJECT_ID,
                    power: neg,
                    toughness: neg,
                    duration: Duration::EndOfTurn,
                    keywords: vec![],
                }),
            });
        }
    }
    if x >= 6 {
        let token_name = reg
            .interner()
            .lookup("Klingon Warrior")
            .expect("Klingon Warrior interned during register()");
        let klingon = reg
            .interner()
            .lookup("Klingon")
            .expect("Klingon interned during register()");
        let warrior = reg
            .interner()
            .lookup("Warrior")
            .expect("Warrior interned during register()");
        let mut subtypes = SubtypeSet::default();
        subtypes.0.insert(klingon);
        subtypes.0.insert(warrior);
        let token = TokenDefinition {
            name: token_name,
            colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![KeywordAbility::Haste],
            abilities: vec![],
        };
        effects.push(Effect::CreateToken {
            controller: entry.controller,
            token: token.clone(),
        });
        effects.push(Effect::CreateToken {
            controller: entry.controller,
            token,
        });
    }
    effects
}
