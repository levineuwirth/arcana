// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Decoy Ploy — `{1}{B}` instant.
//! "Choose one or both —
//! • Return target Villain card from your graveyard to your hand.
//! • Return target Hero card from your graveyard to your hand."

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
    let name = reg.interner_mut().intern("Decoy Ploy");
    let villain = reg.interner_mut().intern("Villain");
    let hero = reg.interner_mut().intern("Hero");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one or both —\n• Return target Villain card from your graveyard to your hand.\n• Return target Hero card from your graveyard to your hand.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 2,
            clauses: vec![
                ModeClause {
                    text: "Return target Villain card from your graveyard to your hand.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new()
                                .with_subtype_sym(villain)
                                .controlled_by(ControllerConstraint::You),
                        },
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Return target Hero card from your graveyard to your hand.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new()
                                .with_subtype_sym(hero)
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
            .with_mode_effects(vec![mode_villain, mode_hero]),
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

fn mode_villain(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    return_mode_target(entry, 0)
}

fn mode_hero(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    return_mode_target(entry, 1)
}
