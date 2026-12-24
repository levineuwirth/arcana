// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bumi Bash — `{3}{R}` sorcery.
//! "Choose one —
//! • Bumi Bash deals damage equal to the number of lands you control to target
//!   creature.
//! • Destroy target land creature or nonbasic land."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bumi Bash");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Bumi Bash deals damage equal to the number of lands you \
                       control to target creature; or destroy target land creature or \
                       nonbasic land."
                    .into(),
                target_requirements: vec![],
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Bumi Bash deals damage equal to the number of lands you \
                                   control to target creature."
                                .into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                        ModeClause {
                            text: "Destroy target land creature or nonbasic land.".into(),
                            target_requirements: vec![TargetRequirement {
                                filter: TargetFilter::Permanent(ObjectFilter {
                                    custom: Some(is_creature_or_nonbasic),
                                    ..ObjectFilter::permanent()
                                        .with_types(TypeLine::LAND.into())
                                }),
                                count: TargetCount::Exactly(1),
                                controller: None,
                            }],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_damage, mode_destroy]),
    )
}

/// Of a land: is it a creature, or not basic, as it is now? An animated basic
/// land is a land creature.
fn is_creature_or_nonbasic(obj: &GameObject, state: &GameState) -> bool {
    state.characteristics_view(obj.id).is_some_and(|c| {
        c.types.is_creature() || c.supertypes.0 & SupertypeSet::BASIC == 0
    })
}

fn mode_damage(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let lands = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*id),
        amount: script::count_matching(state, &lands, entry.controller),
    }]
}

fn mode_destroy(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
