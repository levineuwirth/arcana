// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Orcish Farmer — `{1}{R}{R}` 2/2 Orc.
//! `{T}: Target land becomes a Swamp until its controller's next untap step.`
//! The land's land types are set (CR 305.7) until its controller's next turn
//! begins, which is that player's next untap step here (no turn skips its
//! untap step). GAP: the land keeps the abilities it was printed with.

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
    let name = reg.interner_mut().intern("Orcish Farmer");
    let orc = reg.interner_mut().intern("Orc");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(orc);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Target land becomes a Swamp until its controller's next untap step.".into(),
                cost: ActivationCost::tap_only(),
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
                effect: become_swamp,
            }),
    )
}

fn become_swamp(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "Target land becomes a Swamp": its land types are set (CR 305.7).
    // GAP: it keeps the abilities it was printed with.
    let Some(TargetChoice::Object(land)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    // "Until its controller's next untap step": that player's next turn
    // begins with it.
    let Some(controller) = state.objects.get(*land).map(|o| o.controller) else {
        return Vec::new();
    };
    let mut kinds = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Swamp") { kinds.0.insert(sym); }
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::set_land_types(
            ctx.source, *land, kinds, Duration::UntilYourNextTurn(controller)),
    }]
}
