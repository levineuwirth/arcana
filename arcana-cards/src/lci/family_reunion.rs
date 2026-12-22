// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Family Reunion — `{1}{W}` instant.
//! "Choose one —
//! • Creatures you control get +1/+1 until end of turn.
//! • Creatures you control gain hexproof until end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Family Reunion");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — Creatures you control get +1/+1 until end of turn; or creatures you control gain hexproof until end of turn.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Creatures you control get +1/+1 until end of turn."
                        .into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Creatures you control gain hexproof until end of turn."
                        .into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_pump, mode_hexproof]),
    )
}

fn mode_pump(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    script::ids_matching(state, &filter, entry.controller)
        .into_iter()
        .map(|id| Effect::Pump {
            target: id,
            power: 1,
            toughness: 1,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        })
        .collect()
}

fn mode_hexproof(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    script::ids_matching(state, &filter, entry.controller)
        .into_iter()
        .map(|id| Effect::GrantKeyword {
            target: id,
            keyword: KeywordAbility::Hexproof,
            duration: Duration::EndOfTurn,
        })
        .collect()
}
