// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Moment of Glory — `{W}` sorcery.
//! "Put a +1/+1 counter on target creature you control. If this spell was cast from
//! a graveyard, also put a +1/+1 counter on each other creature you control.
//! Flashback {4}{W}"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Moment of Glory");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{4}{W}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Put a +1/+1 counter on target creature you control. If this spell was cast from a graveyard, also put a +1/+1 counter on each other creature you control.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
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
    let Some(TargetChoice::Object(target_id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let target_id = *target_id;
    let mut effects = vec![Effect::AddCounters {
        target: target_id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }];
    if cast_from_graveyard(state, entry) {
        let others = script::ids_matching(
            state,
            &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            entry.controller,
        );
        for id in others {
            if id != target_id {
                effects.push(Effect::AddCounters {
                    target: id,
                    kind: CounterKind::PlusOnePlusOne,
                    count: 1,
                });
            }
        }
    }
    effects
}

/// A copy keeps the original's `cast_from_zone`, but a copy is not cast (CR
/// 707.10), so it was not cast from a graveyard.
fn cast_from_graveyard(state: &GameState, entry: &StackEntry) -> bool {
    matches!(entry.cast_from_zone, Zone::Graveyard(_))
        && !state.objects.get(entry.id).is_some_and(|o| o.is_spell_copy)
}
