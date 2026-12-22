// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mage Duel — `{2}{G}` sorcery.
//! "This spell costs {2} less to cast if you've cast another instant or sorcery spell this turn.
//! Target creature you control gets +1/+2 until end of turn. Then it fights target creature you
//! don't control."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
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

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mage Duel");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(cost_reduction)
            .with_spell_ability(SpellAbilityDef {
                text: "Target creature you control gets +1/+2 until end of turn. Then it fights target creature you don't control.".into(),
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
                        count: TargetCount::Exactly(1),
                        controller: None,
                    },
                ],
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
    let filter = ObjectFilter::new()
        .with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY));
    if script::spells_cast_this_turn(state, &filter, caster) >= 1 {
        2
    } else {
        0
    }
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(first) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let Some(second) = entry.targets.targets.get(1) else {
        return Vec::new();
    };
    let my_creature = match first {
        TargetChoice::Object(id) => *id,
        TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => return Vec::new(),
    };
    let their_creature = match second {
        TargetChoice::Object(id) => *id,
        TargetChoice::Player(_) | TargetChoice::ObjectOrPlayer(_) => return Vec::new(),
    };
    vec![
        Effect::Pump {
            target: my_creature,
            power: 1,
            toughness: 2,
            duration: Duration::EndOfTurn,
            keywords: Vec::new(),
        },
        Effect::Fight {
            a: my_creature,
            b: their_creature,
        },
    ]
}
