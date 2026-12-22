// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Test of Priorities — `{1}{U}` instant.
//!
//! Choose one —
//! • Power to Engines — Surveil 2, then draw a card.
//! • Power to Life Support — Exile target creature you control. Return that
//!   card to the battlefield under its owner's control at the beginning of the
//!   next end step.

use arcana_core::effects::{DelayedAction, DelayedWhen, Effect};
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

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Test of Priorities");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Power to Engines — Surveil 2, then draw a card.\n\
               • Power to Life Support — Exile target creature you control. Return that card to \
               the battlefield under its owner's control at the beginning of the next end step."
            .into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Power to Engines — Surveil 2, then draw a card.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Power to Life Support — Exile target creature you control. Return that \
                           card to the battlefield under its owner's control at the beginning of \
                           the next end step."
                        .into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                        ),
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
            .with_mode_effects(vec![mode_engines, mode_life_support]),
    )
}

fn mode_engines(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::Surveil {
            player: entry.controller,
            count: 2,
        },
        Effect::DrawCards {
            player: entry.controller,
            count: 1,
        },
    ]
}

fn mode_life_support(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ExileAndSchedule {
        target: *id,
        source: entry.source,
        controller: entry.controller,
        when: DelayedWhen::NextEndStep,
        action: DelayedAction::ReturnFromExileToBattlefield,
    }]
}
