// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Long Road Home — `{1}{W}` instant. "Exile target creature. At the
//! beginning of the next end step, return that card to the battlefield
//! under its owner's control with a +1/+1 counter on it." An exile, and a
//! delayed ability about the exiled card that returns it with the counter.

use arcana_core::effects::{DelayedWhen, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::triggers::PendingTrigger;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Long Road Home");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Exile target creature. At the beginning of the next end step, return that card to the battlefield under its owner's control with a +1/+1 counter on it.".into(),
            target_requirements: vec![TargetRequirement::target_creature()],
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
    let Some(target) = entry.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    // The delayed ability is this spell's (CR 603.7d), about the card this
    // resolution exiled (CR 400.7j).
    vec![
        Effect::ExilePermanent { target: *id },
        Effect::ScheduleDelayedEffectOn {
            source: entry.source,
            affected: *id,
            controller: entry.controller,
            when: DelayedWhen::NextEndStep,
            effect: return_with_a_counter,
        },
    ]
}

/// At the beginning of the next end step: the exiled card returns under its
/// owner's control with a +1/+1 counter on it.
fn return_with_a_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(card) = trig.affected else { return Vec::new(); };
    vec![Effect::ReturnFromExileAs {
        target: card,
        controller: None,
        tapped: false,
        transformed: false,
        counters: vec![(CounterKind::PlusOnePlusOne, 1)],
        becomes: Vec::new(),
    }]
}
