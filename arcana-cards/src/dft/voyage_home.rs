// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Voyage Home — `{5}{W}{U}` sorcery.
//! "Affinity for artifacts (This spell costs {1} less to cast for each
//! artifact you control.)"
//! "You draw three cards and gain 3 life."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Voyage Home");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{W}{U}").expect("valid cost")),
        colors: ColorSet::white() | ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(affinity_for_artifacts)
            .with_spell_ability(SpellAbilityDef {
                text: "You draw three cards and gain 3 life.".into(),
                target_requirements: Vec::new(),
                modal: None,
                effect: resolve,
            }),
    )
}

fn affinity_for_artifacts(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    script::count_matching(
        state,
        &ObjectFilter::permanent()
            .with_types(TypeLine::ARTIFACT.into())
            .controlled_by(ControllerConstraint::You),
        caster,
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::DrawCards {
            player: entry.controller,
            count: 3,
        },
        Effect::GainLife {
            player: entry.controller,
            amount: 3,
        },
    ]
}
