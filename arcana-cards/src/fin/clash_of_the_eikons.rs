// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Clash of the Eikons — `{G}` green sorcery.
//! Choose one or more —
//! • Target creature you control fights target creature an opponent controls.
//! • Remove a lore counter from target Saga you control.
//! • Put a lore counter on target Saga you control.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Clash of the Eikons");
    let saga = reg.interner_mut().intern("Saga");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let saga_filter = ObjectFilter::permanent()
        .with_types(TypeLine::ENCHANTMENT.into())
        .with_subtype_sym(saga)
        .controlled_by(ControllerConstraint::You);
    let spell = SpellAbilityDef {
        text: "Choose one or more — Target creature you control fights target creature an opponent controls; Remove a lore counter from target Saga you control; Put a lore counter on target Saga you control.".into(),
        target_requirements: Vec::new(),
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 3,
            clauses: vec![
                ModeClause {
                    text: "Target creature you control fights target creature an opponent controls.".into(),
                    target_requirements: vec![
                        TargetRequirement {
                            filter: TargetFilter::Creature,
                            count: TargetCount::Exactly(1),
                            controller: Some(ControllerConstraint::You),
                        },
                        TargetRequirement {
                            filter: TargetFilter::Creature,
                            count: TargetCount::Exactly(1),
                            controller: Some(ControllerConstraint::Opponent),
                        },
                    ],
                },
                ModeClause {
                    text: "Remove a lore counter from target Saga you control.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(saga_filter.clone()),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Put a lore counter on target Saga you control.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(saga_filter),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_fight, mode_remove_lore, mode_add_lore]),
    )
}

fn mode_fight(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(a)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let Some(TargetChoice::Object(b)) = entry.targets.targets.get(1) else {
        return Vec::new();
    };
    vec![Effect::Fight { a: *a, b: *b }]
}

fn mode_remove_lore(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let offset = entry
        .modes
        .first()
        .map_or(0, |m| if m.mode_indices.contains(&0) { 2 } else { 0 });
    let Some(TargetChoice::Object(id)) = entry.targets.targets.get(offset) else {
        return Vec::new();
    };
    vec![Effect::RemoveCounters {
        target: *id,
        kind: CounterKind::Lore,
        count: 1,
    }]
}

fn mode_add_lore(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let offset = entry.modes.first().map_or(0, |m| {
        (if m.mode_indices.contains(&0) { 2 } else { 0 })
            + (if m.mode_indices.contains(&1) { 1 } else { 0 })
    });
    let Some(TargetChoice::Object(id)) = entry.targets.targets.get(offset) else {
        return Vec::new();
    };
    vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::Lore,
        count: 1,
    }]
}
