// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vigorbloom Charm — `{G}{W}` instant.
//! "Choose one —
//! • Target permanent you control gains hexproof and indestructible until end of turn.
//! • You draw a card and gain 3 life.
//! • Put a +1/+1 counter on target creature you control. Then it fights target creature an opponent controls."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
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
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vigorbloom Charm");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Target permanent you control gains hexproof and indestructible until end of turn.\n\
               • You draw a card and gain 3 life.\n\
               • Put a +1/+1 counter on target creature you control. Then it fights target creature an opponent controls."
            .into(),
        target_requirements: Vec::new(),
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Target permanent you control gains hexproof and indestructible until \
                           end of turn."
                        .into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent().controlled_by(ControllerConstraint::You),
                        ),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "You draw a card and gain 3 life.".into(),
                    target_requirements: Vec::new(),
                },
                ModeClause {
                    text: "Put a +1/+1 counter on target creature you control. Then it fights \
                           target creature an opponent controls."
                        .into(),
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
            .with_mode_effects(vec![mode_protect, mode_draw, mode_fight]),
    )
}

fn mode_protect(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Hexproof,
            duration: Duration::EndOfTurn,
        },
        Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Indestructible,
            duration: Duration::EndOfTurn,
        },
    ]
}

fn mode_draw(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::DrawCards {
            player: entry.controller,
            count: 1,
        },
        Effect::GainLife {
            player: entry.controller,
            amount: 3,
        },
    ]
}

fn mode_fight(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let (Some(TargetChoice::Object(a)), Some(TargetChoice::Object(b))) =
        (entry.targets.targets.first(), entry.targets.targets.get(1))
    else {
        return Vec::new();
    };
    vec![
        Effect::AddCounters {
            target: *a,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        },
        Effect::Fight { a: *a, b: *b },
    ]
}
