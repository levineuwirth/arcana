// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Perfected Theory — `{U}` Instant.
//! "Choose one —
//! • Target creature has base power and toughness 1/1 until end of turn.
//! • Target creature has base power and toughness 4/5 until end of turn."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Perfected Theory");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Target creature has base power and toughness 1/1 until end of turn; or target creature has base power and toughness 4/5 until end of turn.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Target creature has base power and toughness 1/1 until end of turn.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                        ModeClause {
                            text: "Target creature has base power and toughness 4/5 until end of turn.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_set_1_1, mode_set_4_5]),
    )
}

fn mode_set_1_1(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::SetBasePT {
        target: *id,
        power: 1,
        toughness: 1,
        duration: Duration::EndOfTurn,
    }]
}

fn mode_set_4_5(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::SetBasePT {
        target: *id,
        power: 4,
        toughness: 5,
        duration: Duration::EndOfTurn,
    }]
}
