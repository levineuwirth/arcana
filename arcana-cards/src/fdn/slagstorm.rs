// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Slagstorm — `{1}{R}{R}` sorcery, "Choose one — Slagstorm deals 3 damage to
//! each creature; or Slagstorm deals 3 damage to each player."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Slagstorm");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — Slagstorm deals 3 damage to each creature; or Slagstorm deals 3 damage to each player.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Slagstorm deals 3 damage to each creature.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Slagstorm deals 3 damage to each player.".into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_creatures, mode_players]),
    )
}

fn mode_creatures(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let creatures = script::ids_matching(state, &ObjectFilter::creature(), entry.controller);
    vec![Effect::ForEach {
        targets: creatures,
        effect: Box::new(Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(NULL_OBJECT_ID),
            amount: 3,
        }),
    }]
}

fn mode_players(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    script::all_players(state)
        .into_iter()
        .map(|player| Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Player(player),
            amount: 3,
        })
        .collect()
}
