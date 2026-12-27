// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thelonite Monk — `{2}{G}{G}` 1/2 Insect Monk Cleric.
//! `{T}, Sacrifice a green creature: Target land becomes a Forest.`
//! The land's land types are set, with no end (CR 305.7). GAP: it keeps
//! the abilities it was printed with.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::effects::Effect;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thelonite Monk");
    let insect = reg.interner_mut().intern("Insect");
    let monk = reg.interner_mut().intern("Monk");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);
    subtypes.0.insert(monk);
    subtypes.0.insert(cleric);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Sacrifice a green creature: Target land becomes a Forest.".into(),
                cost: ActivationCost {
                    tap: true,
                    sacrifice_other: Some(ObjectFilter::creature().with_colors(ColorSet::green())),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::new().with_types(TypeLine::LAND.into()),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: become_forest,
            }),
    )
}

fn become_forest(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "Target land becomes a Forest": its land types are set (CR 305.7).
    // GAP: it keeps the abilities it was printed with.
    let Some(TargetChoice::Object(land)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let mut kinds = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Forest") { kinds.0.insert(sym); }
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::set_land_types(
            ctx.source, *land, kinds, Duration::Permanent),
    }]
}
