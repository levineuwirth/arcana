// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gnashing of Teeth — `{1}{B}{B}` sorcery.
//! "Choose one —
//! • Target creature gets -5/-5 until end of turn. If that creature would die this
//!   turn, exile it instead.
//! • Creatures target player controls get -1/-1 until end of turn."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gnashing of Teeth");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — Target creature gets -5/-5 until end of turn. If that creature would die this turn, exile it instead; or creatures target player controls get -1/-1 until end of turn.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Target creature gets -5/-5 until end of turn. If that creature would die this turn, exile it instead.".into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                },
                ModeClause {
                    text: "Creatures target player controls get -1/-1 until end of turn.".into(),
                    target_requirements: vec![TargetRequirement::target_player()],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_minus_five_exile, mode_player_minus_one]),
    )
}

fn mode_minus_five_exile(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::Pump {
            target: *id,
            power: -5,
            toughness: -5,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        },
        Effect::InstallReplacementEffect {
            effect: Box::new(ReplacementEffect {
                source: entry.source,
                id: 0,
                condition: ReplacementCondition::WouldDieSpecific { object_id: *id },
                kind: ReplacementKind::ExileInsteadOfDying,
                is_self_replacement: false,
                duration: ReplacementDuration::EndOfTurn,
                state_gate: None,
            }),
        },
    ]
}

fn mode_player_minus_one(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(target_player)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let creatures = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        *target_player,
    );
    creatures
        .into_iter()
        .map(|id| Effect::Pump {
            target: id,
            power: -1,
            toughness: -1,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        })
        .collect()
}
