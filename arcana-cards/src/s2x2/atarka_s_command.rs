// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Atarka's Command — `{R}{G}` instant. "Choose two — Your opponents
//! can't gain life this turn; Atarka's Command deals 3 damage to each
//! opponent; You may put a land card from your hand onto the
//! battlefield; Creatures you control get +1/+1 and gain reach until
//! end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect,
    ReplacementKind,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Atarka's Command");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose two —\n• Your opponents can't gain life this turn.\n• Atarka's Command deals 3 damage to each opponent.\n• You may put a land card from your hand onto the battlefield.\n• Creatures you control get +1/+1 and gain reach until end of turn.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 2,
            max_modes: 2,
            clauses: vec![
                ModeClause {
                    text: "Your opponents can't gain life this turn.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Atarka's Command deals 3 damage to each opponent.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "You may put a land card from your hand onto the battlefield.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Creatures you control get +1/+1 and gain reach until end of turn.".into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![
                mode_no_life_gain,
                mode_damage_opponents,
                mode_put_land,
                mode_pump_creatures,
            ]),
    )
}

fn mode_no_life_gain(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::InstallReplacementEffect {
        effect: Box::new(ReplacementEffect {
            source: entry.source,
            id: 0,
            condition: ReplacementCondition::WouldGainLife {
                player: ControllerConstraint::Opponent,
            },
            kind: ReplacementKind::MultiplyLifeGain(0),
            is_self_replacement: false,
            duration: ReplacementDuration::EndOfTurn,
            state_gate: None,
        }),
    }]
}

fn mode_damage_opponents(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    script::opponents(state, entry.controller)
        .into_iter()
        .map(|p| Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Player(p),
            amount: 3,
        })
        .collect()
}

fn mode_put_land(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::PutFromHandOntoBattlefield {
        player: entry.controller,
        filter: ObjectFilter::new().with_types(TypeLine::LAND.into()),
        tapped: false,
    }]
}

fn mode_pump_creatures(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let ids = script::ids_matching(state, &filter, entry.controller);
    if ids.is_empty() {
        return Vec::new();
    }
    vec![Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::Pump {
            target: NULL_OBJECT_ID,
            power: 1,
            toughness: 1,
            duration: Duration::EndOfTurn,
            keywords: vec![KeywordAbility::Reach],
        }),
    }]
}
