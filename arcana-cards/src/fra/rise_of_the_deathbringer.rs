// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rise of the Deathbringer — `{4}{B}` Instant.
//! "Choose one —
//! • Draw cards equal to the greatest power among creatures you control.
//!   You lose life equal to the number of cards drawn this way.
//! • All creatures get -3/-3 until end of turn."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rise of the Deathbringer");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Draw cards equal to the greatest power among creatures you control and you lose life equal to the number of cards drawn this way; or all creatures get -3/-3 until end of turn.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Draw cards equal to the greatest power among creatures you control. You lose life equal to the number of cards drawn this way.".into(),
                            target_requirements: Vec::new(),
                        },
                        ModeClause {
                            text: "All creatures get -3/-3 until end of turn.".into(),
                            target_requirements: Vec::new(),
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_draw_lose, mode_shrink_all]),
    )
}

fn mode_draw_lose(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let n = script::max_power_of(state, &filter, entry.controller).max(0) as u32;
    if n == 0 {
        return Vec::new();
    }
    vec![
        Effect::DrawCards {
            player: entry.controller,
            count: n,
        },
        Effect::LoseLife {
            player: entry.controller,
            amount: n,
        },
    ]
}

fn mode_shrink_all(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let ids = script::ids_matching(state, &ObjectFilter::creature(), entry.controller);
    if ids.is_empty() {
        return Vec::new();
    }
    vec![Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::Pump {
            target: NULL_OBJECT_ID,
            power: -3,
            toughness: -3,
            duration: Duration::EndOfTurn,
            keywords: Vec::new(),
        }),
    }]
}
