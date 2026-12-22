// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Test of Conviction — `{1}{W}` sorcery.
//!
//! Choose one —
//! • Battle Stations — Put a +1/+1 counter on each creature you control.
//! • Begin Negotiations — Target opponent draws a card. You draw two cards.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Test of Conviction");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Battle Stations — Put a +1/+1 counter on each creature you control.\n\
               • Begin Negotiations — Target opponent draws a card. You draw two cards."
            .into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Battle Stations — Put a +1/+1 counter on each creature you control."
                        .into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Begin Negotiations — Target opponent draws a card. You draw two cards."
                        .into(),
                    target_requirements: vec![TargetRequirement::target_opponent()],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_battle_stations, mode_begin_negotiations]),
    )
}

fn mode_battle_stations(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let ids = script::ids_matching(state, &filter, entry.controller);
    if ids.is_empty() {
        return Vec::new();
    }
    vec![Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::AddCounters {
            target: NULL_OBJECT_ID,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        }),
    }]
}

fn mode_begin_negotiations(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(opp)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::DrawCards {
            player: *opp,
            count: 1,
        },
        Effect::DrawCards {
            player: entry.controller,
            count: 2,
        },
    ]
}
