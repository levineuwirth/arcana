// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Compel Brutality — `{1}{G}` Instant.
//! "Choose one —
//! • Target creature you control deals damage equal to its power to target
//!   creature or planeswalker an opponent controls.
//! • Target planeswalker you control deals damage equal to its loyalty to
//!   target creature or planeswalker an opponent controls."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Compel Brutality");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let opp_target = TargetRequirement {
        filter: TargetFilter::Permanent(
            ObjectFilter::permanent()
                .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER))
                .controlled_by(ControllerConstraint::Opponent),
        ),
        count: TargetCount::Exactly(1),
        controller: None,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Target creature you control deals damage equal to its power to target creature or planeswalker an opponent controls; or target planeswalker you control deals damage equal to its loyalty to target creature or planeswalker an opponent controls.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Target creature you control deals damage equal to its power to target creature or planeswalker an opponent controls.".into(),
                            target_requirements: vec![
                                TargetRequirement {
                                    filter: TargetFilter::Permanent(
                                        ObjectFilter::creature()
                                            .controlled_by(ControllerConstraint::You),
                                    ),
                                    count: TargetCount::Exactly(1),
                                    controller: None,
                                },
                                opp_target.clone(),
                            ],
                        },
                        ModeClause {
                            text: "Target planeswalker you control deals damage equal to its loyalty to target creature or planeswalker an opponent controls.".into(),
                            target_requirements: vec![
                                TargetRequirement {
                                    filter: TargetFilter::Permanent(
                                        ObjectFilter::permanent()
                                            .with_types(TypeLine::PLANESWALKER.into())
                                            .controlled_by(ControllerConstraint::You),
                                    ),
                                    count: TargetCount::Exactly(1),
                                    controller: None,
                                },
                                opp_target,
                            ],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_creature_bite, mode_planeswalker_bite]),
    )
}

fn mode_creature_bite(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(src)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let Some(TargetChoice::Object(dst)) = entry.targets.targets.get(1) else {
        return Vec::new();
    };
    let amount = script::power_of(state, *src).max(0) as u32;
    if amount == 0 {
        return Vec::new();
    }
    vec![Effect::DealDamage {
        source: *src,
        target: DamageTarget::Object(*dst),
        amount,
    }]
}

fn mode_planeswalker_bite(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(src)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let Some(TargetChoice::Object(dst)) = entry.targets.targets.get(1) else {
        return Vec::new();
    };
    let amount = script::source_counter_count(state, *src, CounterKind::Loyalty);
    if amount == 0 {
        return Vec::new();
    }
    vec![Effect::DealDamage {
        source: *src,
        target: DamageTarget::Object(*dst),
        amount,
    }]
}
