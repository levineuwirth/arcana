// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Charge the Sanctum — `{2}{R/W}` Instant.
//! "Choose one —
//! • Creatures you control get +2/+0 until end of turn.
//! • Target creature gets +2/+0 and gains first strike until end of turn.
//!   Put a +1/+1 counter on it."

use arcana_core::effects::{Effect, KeywordAbility};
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
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Charge the Sanctum");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R/W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Creatures you control get +2/+0 until end of turn; or target creature gets +2/+0 and gains first strike until end of turn, and put a +1/+1 counter on it.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Creatures you control get +2/+0 until end of turn.".into(),
                            target_requirements: Vec::new(),
                        },
                        ModeClause {
                            text: "Target creature gets +2/+0 and gains first strike until end of turn. Put a +1/+1 counter on it.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_pump_all, mode_pump_one]),
    )
}

fn mode_pump_all(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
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
            keywords: Vec::new(),
        }),
    }]
}

fn mode_pump_one(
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
            power: 2,
            toughness: 0,
            duration: Duration::EndOfTurn,
            keywords: vec![KeywordAbility::FirstStrike],
        },
        Effect::AddCounters {
            target: *id,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        },
    ]
}
