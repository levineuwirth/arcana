// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Collision Course — `{1}{W}` Sorcery.
//! "Choose one —
//! • Collision Course deals X damage to target creature, where X is the number
//!   of permanents you control that are creatures and/or Vehicles.
//! • Destroy target artifact."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Collision Course");
    let _vehicle = reg.interner_mut().intern("Vehicle");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };

    let spell = SpellAbilityDef {
        text: "Choose one — Collision Course deals X damage to target creature, where X is the number of permanents you control that are creatures and/or Vehicles; or destroy target artifact.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Collision Course deals X damage to target creature, where X is the number of permanents you control that are creatures and/or Vehicles.".into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                },
                ModeClause {
                    text: "Destroy target artifact.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::new().with_types(TypeLine::ARTIFACT.into()),
                        ),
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
            .with_mode_effects(vec![mode_damage, mode_destroy]),
    )
}

fn mode_damage(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let creatures = script::count_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        entry.controller,
    );
    let noncreature_vehicles = match reg.interner().lookup("Vehicle") {
        Some(vehicle) => script::count_matching(
            state,
            &ObjectFilter::permanent()
                .with_types(TypeLine::ARTIFACT.into())
                .without_types(TypeLine::CREATURE.into())
                .with_subtype_sym(vehicle)
                .controlled_by(ControllerConstraint::You),
            entry.controller,
        ),
        None => 0,
    };
    vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*id),
        amount: creatures + noncreature_vehicles,
    }]
}

fn mode_destroy(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
