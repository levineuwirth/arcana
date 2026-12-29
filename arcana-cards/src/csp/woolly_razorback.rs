// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Woolly Razorback — `{2}{W}{W}` 7/7 Boar Beast.
//!
//! "This creature enters with three ice counters on it." "As long as
//! this creature has an ice counter on it, prevent all combat damage it
//! would deal and it has defender." "Whenever this creature blocks, remove
//! an ice counter from it."
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Woolly Razorback");
    let boar = reg.interner_mut().intern("Boar");
    let beast = reg.interner_mut().intern("Beast");
    // Pre-intern the "ice" counter name so the resolvers can recover it.
    let _ice = reg.interner_mut().intern("ice");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(boar);
    subtypes.0.insert(beast);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(7)),
        toughness: Some(PtValue::Fixed(7)),
        ..Default::default()
    };

    let ice = CounterKind::Named(reg.interner_mut().intern("ice"));
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldDealDamage {
                    source_filter: ObjectFilter { has_counter: Some(ice), ..ObjectFilter::this_object() },
                    target_filter: TargetFilter::AnyTarget,
                    combat: Some(true),
                },
                kind: ReplacementKind::PreventAllDamage,
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            })
            .with_static(vec![ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::CountersAtLeast { kind: ice, min: 1 },
                SelfModification::GrantKeyword(KeywordAbility::Defender),
                Duration::WhileSourceOnBattlefield,
            )])
            .with_enters_with(EntersWithSpec::Counters { kind: ice, count: 3 })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfBlocks,
                intervening_if: None,
                effect: on_block_remove_ice,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_block_remove_ice(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(ice) = reg.interner().lookup("ice") else {
        return Vec::new();
    };
    vec![Effect::RemoveCounters {
        target: trig.source,
        kind: CounterKind::Named(ice),
        count: 1,
    }]
}
