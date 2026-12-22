// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Arcane Epiphany — `{3}{U}{U}` instant.
//! "This spell costs {1} less to cast if you control a Wizard.
//! Draw three cards."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Arcane Epiphany");
    let _ = reg.interner_mut().intern("Wizard");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(SpellAbilityDef {
                text: "This spell costs {1} less to cast if you control a Wizard.\nDraw three cards.".into(),
                target_requirements: vec![],
                modal: None,
                effect: resolve,
            }),
    )
}

fn cost_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    reg: &CardRegistry,
) -> u32 {
    let filter = script::subtype_filter(reg, "Wizard").controlled_by(ControllerConstraint::You);
    if script::count_matching(state, &filter, caster) > 0 {
        1
    } else {
        0
    }
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: entry.controller,
        count: 3,
    }]
}
