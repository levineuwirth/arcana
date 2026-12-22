// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Epic Fight — `{2}{G}` sorcery.
//! "Choose one or both —
//! • Double target creature's power and toughness until end of turn.
//! • Target creature you control fights target creature an opponent controls."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Epic Fight");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one or both —\n• Double target creature's power and toughness until end of turn.\n• Target creature you control fights target creature an opponent controls.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 2,
            clauses: vec![
                ModeClause {
                    text: "Double target creature's power and toughness until end of turn.".into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                },
                ModeClause {
                    text: "Target creature you control fights target creature an opponent controls.".into(),
                    target_requirements: vec![
                        TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        },
                        TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::creature()
                                    .controlled_by(ControllerConstraint::Opponent),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        },
                    ],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_double, mode_fight]),
    )
}

fn mode_double(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let power = script::power_of(state, *id);
    let toughness = script::toughness_of(state, *id);
    vec![Effect::Pump {
        target: *id,
        power,
        toughness,
        duration: Duration::EndOfTurn,
        keywords: vec![],
    }]
}

fn mode_fight(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let offset = if entry
        .modes
        .first()
        .is_some_and(|m| m.mode_indices.contains(&0))
    {
        1
    } else {
        0
    };
    let (Some(TargetChoice::Object(a)), Some(TargetChoice::Object(b))) = (
        entry.targets.targets.get(offset),
        entry.targets.targets.get(offset + 1),
    ) else {
        return Vec::new();
    };
    vec![Effect::Fight { a: *a, b: *b }]
}
