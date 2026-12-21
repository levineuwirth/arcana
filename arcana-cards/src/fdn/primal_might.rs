// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Primal Might — `{X}{G}` sorcery, "Target creature you control gets +X/+X
//! until end of turn. Then it fights up to one target creature you don't
//! control."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Primal Might");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target creature you control gets +X/+X until end of turn. Then it fights up to one target creature you don't control.".into(),
            target_requirements: vec![
                TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                },
                TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
                    ),
                    count: TargetCount::UpTo(1),
                    controller: None,
                },
            ],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(first) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let yours = match first {
        TargetChoice::Object(id) => *id,
        TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => return Vec::new(),
    };
    let x = entry.x_value.unwrap_or(0) as i32;
    let mut effects = vec![Effect::Pump {
        target: yours,
        power: x,
        toughness: x,
        duration: Duration::EndOfTurn,
        keywords: vec![],
    }];
    if let Some(second) = entry.targets.targets.get(1) {
        let theirs = match second {
            TargetChoice::Object(id) => Some(*id),
            TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => None,
        };
        if let Some(opponent_creature) = theirs {
            effects.push(Effect::Fight {
                a: yours,
                b: opponent_creature,
            });
        }
    }
    effects
}
