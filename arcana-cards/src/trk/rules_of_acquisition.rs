// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rules of Acquisition — `{3}{U}{U}` sorcery.
//!
//! Choose one —
//! • Follow the 3rd Rule — Gain control of target nonland permanent an opponent
//!   controls. That opponent draws three cards.
//! • Follow the 98th Rule — Target opponent gains control of target nonland
//!   permanent you control. If they do, you draw three cards.

use arcana_core::effects::Effect;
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
    let name = reg.interner_mut().intern("Rules of Acquisition");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Follow the 3rd Rule — Gain control of target nonland permanent an opponent \
               controls. That opponent draws three cards.\n\
               • Follow the 98th Rule — Target opponent gains control of target nonland permanent \
               you control. If they do, you draw three cards."
            .into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Follow the 3rd Rule — Gain control of target nonland permanent an \
                           opponent controls. That opponent draws three cards."
                        .into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent()
                                .without_types(TypeLine::LAND.into())
                                .controlled_by(ControllerConstraint::Opponent),
                        ),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Follow the 98th Rule — Target opponent gains control of target nonland \
                           permanent you control. If they do, you draw three cards."
                        .into(),
                    target_requirements: vec![
                        TargetRequirement::target_opponent(),
                        TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::permanent()
                                    .without_types(TypeLine::LAND.into())
                                    .controlled_by(ControllerConstraint::You),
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
            .with_mode_effects(vec![mode_3rd_rule, mode_98th_rule]),
    )
}

fn mode_3rd_rule(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let opp = script::target_controller(state, *id, entry.controller);
    vec![
        Effect::ChangeControl {
            target: *id,
            new_controller: entry.controller,
        },
        Effect::DrawCards {
            player: opp,
            count: 3,
        },
    ]
}

fn mode_98th_rule(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Player(opp)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let Some(TargetChoice::Object(id)) = entry.targets.targets.get(1) else {
        return Vec::new();
    };
    let opp_legal = (*opp as usize) < state.players.len() && state.player(*opp).is_alive();
    let perm_legal = state.objects.get(*id).is_some_and(|o| {
        o.zone.is_battlefield()
            && o.controller == entry.controller
            && state
                .characteristics_view(*id)
                .is_some_and(|c| !c.types.is_land())
    });
    if !opp_legal || !perm_legal {
        return Vec::new();
    }
    vec![
        Effect::ChangeControl {
            target: *id,
            new_controller: *opp,
        },
        Effect::DrawCards {
            player: entry.controller,
            count: 3,
        },
    ]
}
