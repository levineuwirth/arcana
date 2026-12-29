// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Captivating Vampire — `{1}{B}{B}` 2/2 Vampire.
//! "Other Vampire creatures you control get +1/+1."; "Tap five untapped Vampires
//!  you control: Gain control of target creature. It becomes a Vampire in
//!  addition to its other types."
//!
//! The activated ability taps five untapped Vampires you control (`tap_other`
//! with `tap_other_count`). Neither the control nor the type it gives has a
//! duration.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Captivating Vampire");
    let vampire = reg.interner_mut().intern("Vampire");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(vampire);

    let vampire_filter = script::subtype_filter(reg, "Vampire");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![],
        ..Default::default()
    };

    // "Other Vampire creatures you control get +1/+1."
    let other_vampires = ObjectFilter::creature()
        .with_subtype_sym(vampire)
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_vampires,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_activated_ability(ActivatedAbilityDef {
                text: "Tap five untapped Vampires you control: Gain control of target creature. It becomes a Vampire in addition to its other types.".into(),
                cost: ActivationCost {
                    tap_other: Some(vampire_filter),
                    tap_other_count: 5,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: gain_control,
            }),
    )
}

fn gain_control(_state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    let Some(target) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let TargetChoice::Object(id) = target else {
        return Vec::new();
    };
    let mut vampire = SubtypeSet::default();
    vampire.0.insert(
        reg.interner()
            .lookup("Vampire")
            .expect("interned in register"),
    );
    vec![
        Effect::ChangeControl {
            target: *id,
            new_controller: ctx.controller,
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::add_subtypes(ctx.source, *id, vampire, Duration::Permanent),
        },
    ]
}
