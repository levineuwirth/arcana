// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Azula Always Lies — `{1}{B}` instant — Lesson.
//! "Choose one or both —
//! • Target creature gets -1/-1 until end of turn.
//! • Put a +1/+1 counter on target creature."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, CounterKind, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Azula Always Lies");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        subtypes: SubtypeSet::from_names(reg.interner_mut(), ["Lesson"]),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one or both — Target creature gets -1/-1 until end of turn; \
                       or put a +1/+1 counter on target creature."
                    .into(),
                target_requirements: vec![],
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 2,
                    clauses: vec![
                        ModeClause {
                            text: "Target creature gets -1/-1 until end of turn.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                        ModeClause {
                            text: "Put a +1/+1 counter on target creature.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_shrink, mode_counter]),
    )
}

// Each mode has one target, in card order: the first mode's is the first target
// and the second mode's the last, whether one mode was chosen or both.

fn mode_shrink(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Pump {
        target: *id,
        power: -1,
        toughness: -1,
        duration: Duration::EndOfTurn,
        keywords: vec![],
    }]
}

fn mode_counter(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.last() else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
