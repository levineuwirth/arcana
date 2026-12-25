// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sanguine Indulgence — `{3}{B}` sorcery, "This spell costs {3} less to cast
//! if you've gained 3 or more life this turn. Return up to two target creature
//! cards from your graveyard to your hand."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sanguine Indulgence");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(SpellAbilityDef {
                text: "This spell costs {3} less to cast if you've gained 3 or more life this turn. Return up to two target creature cards from your graveyard to your hand.".into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::creature(),
                    }
                    .owned_by(ControllerConstraint::You),
                    count: TargetCount::UpTo(2),
                    controller: Some(ControllerConstraint::You),
                }],
                modal: None,
                effect: resolve,
            }),
    )
}

fn cost_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    if script::life_gained_this_turn(state, caster) >= 3 {
        3
    } else {
        0
    }
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    entry
        .targets
        .targets
        .iter()
        .filter_map(|target| match target {
            TargetChoice::Object(id) => Some(Effect::ReturnFromGraveyardToHand { target: *id }),
            TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => None,
        })
        .collect()
}
