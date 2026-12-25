// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rydia's Return — `{3}{G}{G}` Sorcery.
//! Choose one —
//! • Creatures you control get +3/+3 until end of turn.
//! • Return up to two target permanent cards from your graveyard to your hand.

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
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
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rydia's Return");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };

    let permanent_types = TypeLine(
        TypeLine::CREATURE
            | TypeLine::ENCHANTMENT
            | TypeLine::ARTIFACT
            | TypeLine::LAND
            | TypeLine::PLANESWALKER
            | TypeLine::BATTLE,
    );

    let spell = SpellAbilityDef {
        text: "Choose one — Creatures you control get +3/+3 until end of turn; or return up to two target permanent cards from your graveyard to your hand.".into(),
        target_requirements: Vec::new(),
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Creatures you control get +3/+3 until end of turn.".into(),
                    target_requirements: Vec::new(),
                },
                ModeClause {
                    text: "Return up to two target permanent cards from your graveyard to your hand.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new().with_types_any(permanent_types),
                        }
                        .owned_by(ControllerConstraint::You),
                        count: TargetCount::UpTo(2),
                        controller: Some(ControllerConstraint::You),
                    }],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_pump, mode_return]),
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
            power: 3,
            toughness: 3,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        })
        .collect()
}

fn mode_return(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut out = Vec::new();
    for choice in &entry.targets.targets {
        if let TargetChoice::Object(id) = choice {
            out.push(Effect::ReturnFromGraveyardToHand { target: *id });
        }
    }
    out
}
