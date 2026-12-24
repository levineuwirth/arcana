// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Plow Through — `{G}` Sorcery.
//! "Choose one —
//!  • Target creature you control fights target creature an opponent controls.
//!  • Destroy target Vehicle."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Plow Through");
    let vehicle = reg.interner_mut().intern("Vehicle");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };

    let spell = SpellAbilityDef {
        text: "Choose one — Target creature you control fights target creature an opponent controls; or destroy target Vehicle.".into(),
        target_requirements: Vec::new(),
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Target creature you control fights target creature an opponent controls.".into(),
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
                                ObjectFilter::creature()
                                    .controlled_by(ControllerConstraint::Opponent),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        },
                    ],
                },
                ModeClause {
                    text: "Destroy target Vehicle.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent()
                                .with_types(TypeLine::ARTIFACT.into())
                                .with_subtype_sym(vehicle),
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
            .with_mode_effects(vec![mode_fight, mode_destroy_vehicle]),
    )
}

fn mode_fight(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let (Some(TargetChoice::Object(a)), Some(TargetChoice::Object(b))) =
        (entry.targets.targets.first(), entry.targets.targets.get(1))
    else {
        return Vec::new();
    };
    vec![Effect::Fight { a: *a, b: *b }]
}

fn mode_destroy_vehicle(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
