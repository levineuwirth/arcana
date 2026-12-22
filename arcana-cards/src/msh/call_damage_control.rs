// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Call Damage Control — `{1}{G}` sorcery.
//! "Choose up to two. Return those cards from your graveyard to your hand.
//! • Target artifact card.
//! • Target creature card.
//! • Target enchantment card.
//! • Target land card."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Call Damage Control");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose up to two. Return those cards from your graveyard to your hand.\n• Target artifact card.\n• Target creature card.\n• Target enchantment card.\n• Target land card.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 0,
            max_modes: 2,
            clauses: vec![
                ModeClause {
                    text: "Target artifact card.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new()
                                .with_types(TypeLine::ARTIFACT.into())
                                .controlled_by(ControllerConstraint::You),
                        },
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Target creature card.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new()
                                .with_types(TypeLine::CREATURE.into())
                                .controlled_by(ControllerConstraint::You),
                        },
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Target enchantment card.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new()
                                .with_types(TypeLine::ENCHANTMENT.into())
                                .controlled_by(ControllerConstraint::You),
                        },
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Target land card.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new()
                                .with_types(TypeLine::LAND.into())
                                .controlled_by(ControllerConstraint::You),
                        },
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![
                mode_artifact,
                mode_creature,
                mode_enchantment,
                mode_land,
            ]),
    )
}

fn return_mode_target(entry: &StackEntry, mode_idx: usize) -> Vec<Effect> {
    let Some(pos) = entry
        .modes
        .first()
        .and_then(|m| m.mode_indices.iter().position(|&i| i == mode_idx))
    else {
        return Vec::new();
    };
    let Some(TargetChoice::Object(id)) = entry.targets.targets.get(pos) else {
        return Vec::new();
    };
    vec![Effect::ReturnFromGraveyardToHand { target: *id }]
}

fn mode_artifact(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    return_mode_target(entry, 0)
}

fn mode_creature(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    return_mode_target(entry, 1)
}

fn mode_enchantment(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    return_mode_target(entry, 2)
}

fn mode_land(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    return_mode_target(entry, 3)
}
