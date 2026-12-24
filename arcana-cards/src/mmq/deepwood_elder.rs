// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Deepwood Elder — `{G}{G}` 2/2 Creature — Dryad Spellshaper.
//! `{X}{G}{G}, {T}, Discard a card: X target lands become Forests until end of turn.`
//! X target lands' land types are set to Forest until end of turn (CR 305.7).
//! GAP: each keeps the abilities it was printed with.

use arcana_core::effects::Effect;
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

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Deepwood Elder");
    let dryad = reg.interner_mut().intern("Dryad");
    let spellshaper = reg.interner_mut().intern("Spellshaper");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dryad);
    subtypes.0.insert(spellshaper);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{X}{G}{G}, {T}, Discard a card: X target lands become Forests until end of turn.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{X}{G}{G}").unwrap(),
                    tap: true,
                    discard_other: Some(ObjectFilter::default()),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::new().with_types(TypeLine::LAND.into()),
                    ),
                    count: TargetCount::X,
                    controller: None,
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: make_forests,
            }),
    )
}

fn make_forests(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "X target lands become Forests": each land's land types are set
    // (CR 305.7). GAP: it keeps the abilities it was printed with.
    let mut forest = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Forest") { forest.0.insert(sym); }
    ctx.targets
        .targets
        .iter()
        .filter_map(|t| match t {
            TargetChoice::Object(land) => Some(Effect::InstallContinuousEffect {
                effect: ContinuousEffect::set_land_types(
                    ctx.source, *land, forest.clone(), Duration::EndOfTurn),
            }),
            _ => None,
        })
        .collect()
}
