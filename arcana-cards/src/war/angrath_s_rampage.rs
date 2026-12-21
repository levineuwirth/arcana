// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Angrath's Rampage — `{B}{R}` sorcery.
//! "Choose one —
//! • Target player sacrifices an artifact of their choice.
//! • Target player sacrifices a creature of their choice.
//! • Target player sacrifices a planeswalker of their choice."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Angrath's Rampage");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}{R}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — Target player sacrifices an artifact of their choice; or target player sacrifices a creature of their choice; or target player sacrifices a planeswalker of their choice.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Target player sacrifices an artifact of their choice.".into(),
                    target_requirements: vec![TargetRequirement::target_player()],
                },
                ModeClause {
                    text: "Target player sacrifices a creature of their choice.".into(),
                    target_requirements: vec![TargetRequirement::target_player()],
                },
                ModeClause {
                    text: "Target player sacrifices a planeswalker of their choice.".into(),
                    target_requirements: vec![TargetRequirement::target_player()],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_artifact, mode_creature, mode_planeswalker]),
    )
}

fn mode_artifact(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(player)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Sacrifice {
        player: *player,
        filter: ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
        count: 1,
    }]
}

fn mode_creature(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(player)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Sacrifice {
        player: *player,
        filter: ObjectFilter::creature(),
        count: 1,
    }]
}

fn mode_planeswalker(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(player)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Sacrifice {
        player: *player,
        filter: ObjectFilter::permanent().with_types(TypeLine::PLANESWALKER.into()),
        count: 1,
    }]
}
