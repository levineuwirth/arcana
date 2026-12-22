// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cloak and Phaser — `{8}{U}` sorcery.
//!
//! Strange new worlds — This spell costs {X} less to cast, where X is the
//! number of differently named lands you control.
//! Create two 2/2 black Romulan creature tokens. Draw two cards, then discard
//! a card.

use std::collections::HashSet;

use arcana_core::effects::{DiscardChoice, Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cloak and Phaser");
    let _romulan = reg.interner_mut().intern("Romulan");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{8}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(SpellAbilityDef {
                text: "Strange new worlds — This spell costs {X} less to cast, where X is the \
                       number of differently named lands you control. Create two 2/2 black \
                       Romulan creature tokens. Draw two cards, then discard a card."
                    .into(),
                target_requirements: vec![],
                modal: None,
                effect: resolve,
            }),
    )
}

fn cost_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    let land_filter = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let mut names = HashSet::new();
    for id in script::ids_matching(state, &land_filter, caster) {
        if let Some(view) = state.characteristics_view(id) {
            if view.name != 0 {
                names.insert(view.name);
            }
        }
    }
    names.len() as u32
}

fn resolve(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let romulan = reg
        .interner()
        .lookup("Romulan")
        .expect("Romulan interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(romulan);
    let token = TokenDefinition {
        name: romulan,
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![],
        abilities: vec![],
    };
    vec![
        Effect::CreateToken {
            controller: entry.controller,
            token: token.clone(),
        },
        Effect::CreateToken {
            controller: entry.controller,
            token,
        },
        Effect::DrawCards {
            player: entry.controller,
            count: 2,
        },
        Effect::Discard {
            player: entry.controller,
            count: 1,
            choice: DiscardChoice::ControllerChooses,
        },
    ]
}
