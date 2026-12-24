// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sapling Nursery — `{6}{G}{G}` enchantment.
//! "Affinity for Forests (This spell costs {1} less to cast for each Forest
//! you control.)
//! Landfall — Whenever a land you control enters, create a 3/4 green Treefolk
//! creature token with reach.
//! {1}{G}, Exile this enchantment: Treefolk and Forests you control gain
//! indestructible until end of turn."
//!
//! The Forest filter also asks for a land, so that a creature with every
//! creature type is not taken for a Forest.

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sapling Nursery");
    // Looked up again when the abilities resolve.
    let _ = reg.interner_mut().intern("Forest");
    let _ = reg.interner_mut().intern("Treefolk");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{6}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(affinity_for_forests)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::permanent()
                        .with_types(TypeLine::LAND.into())
                        .controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: landfall_treefolk,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{G}, Exile this enchantment: Treefolk and Forests you control \
                       gain indestructible until end of turn."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{G}").expect("valid cost"),
                    exile_self: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: grant_indestructible,
            }),
    )
}

fn forests_you_control(reg: &CardRegistry) -> ObjectFilter {
    script::subtype_filter(reg, "Forest")
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You)
}

fn affinity_for_forests(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    reg: &CardRegistry,
) -> u32 {
    script::count_matching(state, &forests_you_control(reg), caster)
}

/// A 3/4 green Treefolk creature token with reach.
fn treefolk_token(reg: &CardRegistry) -> TokenDefinition {
    let treefolk = reg.interner().lookup("Treefolk").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(treefolk);
    TokenDefinition {
        name: treefolk,
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Reach],
        abilities: Vec::new(),
    }
}

fn landfall_treefolk(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: treefolk_token(reg),
    }]
}

/// The permanents are fixed as the ability resolves; one that is both a
/// Treefolk and a Forest is taken once.
fn grant_indestructible(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let treefolk = script::subtype_filter(reg, "Treefolk")
        .controlled_by(ControllerConstraint::You);
    let mut ids = script::ids_matching(state, &treefolk, ctx.controller);
    for id in script::ids_matching(state, &forests_you_control(reg), ctx.controller) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.into_iter()
        .map(|id| Effect::GrantKeyword {
            target: id,
            keyword: KeywordAbility::Indestructible,
            duration: Duration::EndOfTurn,
        })
        .collect()
}
