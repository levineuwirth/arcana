// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Twisted Fates — `{2}{W}{W}{B}` sorcery, "Destroy target nonland permanent.
//! Put a +1/+1 counter on each creature target player controls."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{
    Characteristics, ILLEGAL_TARGET_ID, ILLEGAL_TARGET_PLAYER, NULL_OBJECT_ID,
};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Twisted Fates");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}{B}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Destroy target nonland permanent. Put a +1/+1 counter on each creature target \
                   player controls."
                .into(),
            target_requirements: vec![
                TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent().without_types(TypeLine::LAND.into()),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                },
                TargetRequirement::target_player(),
            ],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(TargetChoice::Object(id)) = entry.targets.targets.first() {
        if *id != ILLEGAL_TARGET_ID {
            effects.push(Effect::DestroyPermanent { target: *id });
        }
    }
    if let Some(TargetChoice::Player(player)) = entry.targets.targets.get(1) {
        if *player != ILLEGAL_TARGET_PLAYER {
            let creatures = script::ids_matching(
                state,
                &ObjectFilter::creature().controlled_by(ControllerConstraint::Player(*player)),
                entry.controller,
            );
            if !creatures.is_empty() {
                effects.push(Effect::ForEach {
                    targets: creatures,
                    effect: Box::new(Effect::AddCounters {
                        target: NULL_OBJECT_ID,
                        kind: CounterKind::PlusOnePlusOne,
                        count: 1,
                    }),
                });
            }
        }
    }
    effects
}
