// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Shilgengar, Sire of Famine — `{3}{B}{B}` 6/6 Legendary Creature —
//! Elder Demon.
//! Flying.
//! Sacrifice another creature: Create a Blood token. If you sacrificed an
//! Angel this way, create a number of Blood tokens equal to its toughness
//! instead.
//! {W/B}{W/B}{W/B}, Sacrifice six Blood tokens: Return each creature card
//! from your graveyard to the battlefield with a finality counter on it.
//! Those creatures are Vampires in addition to their other types.

use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::layers::{ContinuousEffect, Duration};

pub fn register(reg: &mut CardRegistry) -> CardId {
    reg.interner_mut().intern("finality");
    reg.interner_mut().intern("Vampire");
    let name = reg.interner_mut().intern("Shilgengar, Sire of Famine");
    let _angel = reg.interner_mut().intern("Angel");
    let elder = reg.interner_mut().intern("Elder");
    let demon = reg.interner_mut().intern("Demon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elder);
    subtypes.0.insert(demon);
    let _blood = reg.interner_mut().intern("Blood");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(6)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };
    let blood_filter = script::subtype_filter(reg, "Blood").tokens_only();
    reg.register(
        CardDefinition::new(name, chars)
            // Sacrifice another creature: Create a Blood token.
            .with_activated_ability(ActivatedAbilityDef {
                text: "Sacrifice another creature: Create a Blood token.".into(),
                cost: ActivationCost {
                    sacrifice_other: Some(ObjectFilter {
                        exclude_source: true,
                        types: Some(TypeLine::CREATURE.into()),
                        ..ObjectFilter::default()
                    }),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: make_blood,
            })
            // {W/B}{W/B}{W/B}, Sacrifice six Blood: mass reanimation.
            .with_activated_ability(ActivatedAbilityDef {
                text: "{W/B}{W/B}{W/B}, Sacrifice six Blood tokens: Return each creature card from your graveyard to the battlefield with a finality counter on it. Those creatures are Vampires in addition to their other types.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{W/B}{W/B}{W/B}").expect("valid cost"),
                    sacrifice_other: Some(blood_filter),
                    sacrifice_other_count: 6,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: mass_reanimate,
            }),
    )
}

fn make_blood(state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    let Some(&paid) = ctx.sacrificed.first() else { return Vec::new() };
    // "Instead" covers every Angel, one of toughness 0 too.
    let count = if script::was(state, paid, &script::subtype_filter(reg, "Angel"), ctx.controller) {
        script::toughness_of(state, paid).max(0) as u32
    } else {
        1
    };
    vec![Effect::CreateCommodityToken { controller: ctx.controller, kind: CommodityToken::Blood, count }]
}

fn mass_reanimate(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // The counter is put; the engine has no rule for it yet (A1.5os).
    let Some(finality) = reg.interner().lookup("finality") else { return Vec::new(); };
    let mut vampire = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Vampire") { vampire.0.insert(sym); }
    // "Those creatures are Vampires in addition to their other types."
    let becomes = vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::add_subtypes(NULL_OBJECT_ID, NULL_OBJECT_ID, vampire, Duration::WhileSourceOnBattlefield),
    }];
    script::graveyard_ids_matching(state, &ObjectFilter::creature(), ctx.controller, ctx.controller)
        .into_iter()
        .map(|card| Effect::ReturnFromGraveyardAs { target: card, controller: None, tapped: false, transformed: false, counters: vec![(CounterKind::Named(finality), 1)], becomes: becomes.clone() })
        .collect()
}
