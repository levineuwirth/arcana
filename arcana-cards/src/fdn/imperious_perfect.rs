// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Imperious Perfect — `{2}{G}` 2/2 Elf Warrior.
//! "Other Elves you control get +1/+1."
//! "{G}, {T}: Create a 1/1 green Elf Warrior creature token."

use arcana_core::effects::Effect;
use arcana_core::effects::TokenDefinition;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Imperious Perfect");
    // A token is named for all its subtypes, as printed (CR 111.4).
    let _ = reg.interner_mut().intern("Elf Warrior");
    let elf = reg.interner_mut().intern("Elf");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    // "Other Elves you control get +1/+1."
    let other_elves = ObjectFilter::permanent()
        .with_subtype_sym(elf)
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_elves,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_activated_ability(ActivatedAbilityDef {
                text: "{G}, {T}: Create a 1/1 green Elf Warrior creature token.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{G}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: make_elf_token,
            }),
    )
}

fn make_elf_token(_state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    let elf = reg.interner().lookup("Elf").unwrap_or_default();
    let warrior = reg.interner().lookup("Warrior").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    subtypes.0.insert(warrior);
    vec![Effect::CreateToken {
        controller: ctx.controller,
        token: TokenDefinition {
            name: reg
                .interner()
                .lookup("Elf Warrior")
                .expect("Elf Warrior interned during register()"),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        },
    }]
}
