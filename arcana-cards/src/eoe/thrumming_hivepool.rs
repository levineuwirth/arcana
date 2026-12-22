// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thrumming Hivepool — `{6}` artifact.
//! "Affinity for Slivers (This spell costs {1} less to cast for each Sliver
//! you control.)
//! Slivers you control have double strike and haste.
//! At the beginning of your upkeep, create two 1/1 colorless Sliver creature
//! tokens."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thrumming Hivepool");
    let sliver = reg.interner_mut().intern("Sliver");
    let sliver_filter = ObjectFilter::permanent()
        .with_subtype_sym(sliver)
        .controlled_by(ControllerConstraint::You);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{6}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(affinity_for_slivers)
            .with_static(vec![
                ContinuousEffect::filtered_keyword(
                    NULL_OBJECT_ID,
                    sliver_filter.clone(),
                    KeywordAbility::DoubleStrike,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::filtered_keyword(
                    NULL_OBJECT_ID,
                    sliver_filter,
                    KeywordAbility::Haste,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: upkeep_create_slivers,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn affinity_for_slivers(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    reg: &CardRegistry,
) -> u32 {
    let filter = script::subtype_filter(reg, "Sliver").controlled_by(ControllerConstraint::You);
    script::count_matching(state, &filter, caster)
}

fn upkeep_create_slivers(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let sliver = reg.interner().lookup("Sliver").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(sliver);
    let token = TokenDefinition {
        name: sliver,
        colors: ColorSet::colorless(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: Vec::new(),
        abilities: Vec::new(),
    };
    vec![
        Effect::CreateToken {
            controller: trig.controller,
            token: token.clone(),
        },
        Effect::CreateToken {
            controller: trig.controller,
            token,
        },
    ]
}
