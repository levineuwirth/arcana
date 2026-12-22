// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Red Alert! — `{2}{R}` instant.
//!
//! This spell costs {2} less to cast if a creature is attacking you.
//! Creatures you control get +2/+0 until end of turn.

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Red Alert!");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(SpellAbilityDef {
                text: "This spell costs {2} less to cast if a creature is attacking you. \
                       Creatures you control get +2/+0 until end of turn."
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
    let attacking_you = state.combat.as_ref().is_some_and(|c| {
        c.attackers.iter().any(|a| {
            a.defending_player == caster
                && a.defending_planeswalker.is_none()
                && state.is_creature_now(a.object_id)
        })
    });
    if attacking_you {
        2
    } else {
        0
    }
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let ids = script::ids_matching(state, &filter, entry.controller);
    if ids.is_empty() {
        return Vec::new();
    }
    vec![Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::Pump {
            target: NULL_OBJECT_ID,
            power: 2,
            toughness: 0,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        }),
    }]
}
