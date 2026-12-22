// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Seeker's Folly — `{2}{B}` sorcery, "Choose one — Target opponent discards
//! two cards; or creatures your opponents control get -1/-1 until end of turn."

use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Seeker's Folly");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — Target opponent discards two cards; or creatures your opponents control get -1/-1 until end of turn.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Target opponent discards two cards.".into(),
                    target_requirements: vec![TargetRequirement::target_opponent()],
                },
                ModeClause {
                    text: "Creatures your opponents control get -1/-1 until end of turn.".into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_discard, mode_debuff]),
    )
}

fn mode_discard(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let opponent = match target {
        TargetChoice::Player(p) => *p,
        TargetChoice::Object(_) | TargetChoice::ObjectOrPlayer(_) => return Vec::new(),
    };
    vec![Effect::Discard {
        player: opponent,
        count: 2,
        choice: DiscardChoice::ControllerChooses,
    }]
}

fn mode_debuff(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let creatures = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
        entry.controller,
    );
    vec![Effect::ForEach {
        targets: creatures,
        effect: Box::new(Effect::Pump {
            target: NULL_OBJECT_ID,
            power: -1,
            toughness: -1,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        }),
    }]
}
