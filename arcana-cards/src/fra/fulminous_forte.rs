// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fulminous Forte — `{2}{R}` Instant.
//! "Choose one —
//! • Fulminous Forte deals 1 damage to each creature and planeswalker your
//!   opponents control.
//! • Fulminous Forte deals 5 damage to target creature or planeswalker."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fulminous Forte");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Fulminous Forte deals 1 damage to each creature and planeswalker your opponents control; or Fulminous Forte deals 5 damage to target creature or planeswalker.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Fulminous Forte deals 1 damage to each creature and planeswalker your opponents control.".into(),
                            target_requirements: Vec::new(),
                        },
                        ModeClause {
                            text: "Fulminous Forte deals 5 damage to target creature or planeswalker.".into(),
                            target_requirements: vec![TargetRequirement {
                                filter: TargetFilter::Permanent(
                                    ObjectFilter::permanent().with_types_any(TypeLine(
                                        TypeLine::CREATURE | TypeLine::PLANESWALKER,
                                    )),
                                ),
                                count: TargetCount::Exactly(1),
                                controller: None,
                            }],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_sweep, mode_single]),
    )
}

fn mode_sweep(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::permanent()
        .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER))
        .controlled_by(ControllerConstraint::Opponent);
    script::ids_matching(state, &filter, entry.controller)
        .into_iter()
        .map(|id| Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(id),
            amount: 1,
        })
        .collect()
}

fn mode_single(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*id),
        amount: 5,
    }]
}
