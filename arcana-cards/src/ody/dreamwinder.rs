// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dreamwinder — `{3}{U}` 4/3 Serpent.
//! "This creature can't attack unless defending player controls an
//! Island."
//! "{U}, Sacrifice an Island: Target land becomes an Island until end of
//! turn."
//!
//! The attack-restriction static has no expressible primitive, so it is
//! GAP'd. The activated ability's cost (mana {U} + sacrifice a chosen
//! Island via sacrifice_other) and its target (a land) are wired, and
//! "becomes an Island" sets the land's land types (CR 305.7); GAP: the
//! land keeps the abilities it was printed with.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dreamwinder");
    let serpent = reg.interner_mut().intern("Serpent");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(serpent);

    let island = reg.interner_mut().intern("Island");
    let island_filter = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .with_subtype_sym(island);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    // GAP: "This creature can't attack unless defending player controls an
    // Island." — a conditional attack-restriction static with no expressible
    // primitive.

    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{U}, Sacrifice an Island: Target land becomes an Island until end of turn."
                .into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{U}").expect("valid cost"),
                sacrifice_other: Some(island_filter),
                ..ActivationCost::default()
            },
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::permanent().with_types(TypeLine::LAND.into()),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: become_island,
        }),
    )
}

fn become_island(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "Target land becomes an Island": its land types are set (CR 305.7).
    // GAP: it keeps the abilities it was printed with.
    let Some(TargetChoice::Object(land)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let mut kinds = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Island") { kinds.0.insert(sym); }
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::set_land_types(
            ctx.source, *land, kinds, Duration::EndOfTurn),
    }]
}
