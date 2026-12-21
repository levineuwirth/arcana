// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Surgical Precision — `{1}{W}` sorcery.
//! "Choose one —
//! • Destroy target creature with toughness 4 or greater. You gain 1 life.
//! • You draw a card and gain 2 life."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, PtCondition, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Surgical Precision");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Destroy target creature with toughness 4 or greater. You gain 1 life.\n\
               • You draw a card and gain 2 life."
            .into(),
        target_requirements: Vec::new(),
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Destroy target creature with toughness 4 or greater. You gain 1 life."
                        .into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(ObjectFilter {
                            toughness_condition: Some(PtCondition::Ge(4)),
                            ..ObjectFilter::creature()
                        }),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "You draw a card and gain 2 life.".into(),
                    target_requirements: Vec::new(),
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_destroy, mode_draw]),
    )
}

fn mode_destroy(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::DestroyPermanent { target: *id },
        Effect::GainLife {
            player: entry.controller,
            amount: 1,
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
            amount: 2,
        },
    ]
}
