// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ordeal of Nylea — `{1}{G}` enchantment — Aura.
//! "Enchant creature. Whenever enchanted creature attacks, put a +1/+1
//!  counter on it. Then if it has three or more +1/+1 counters on it,
//!  sacrifice this Aura. When you sacrifice this Aura, search your library
//!  for up to two basic land cards, put them onto the battlefield tapped,
//!  then shuffle."
//!
//! The host-attack trigger puts a +1/+1 counter on the enchanted (attacking)
//! creature via `trig.attacking_creature()`, and counts its counters once
//! that one is placed, so a replacement that adds or prevents counters is
//! seen. The search triggers on any sacrifice of this Aura.

use arcana_core::effects::{Condition, Effect, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ordeal of Nylea");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::SelfAttacks),
                },
                intervening_if: None,
                effect: on_host_attacks,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Sacrificed {
                    filter: ObjectFilter::this_object(),
                },
                intervening_if: None,
                effect: on_sacrificed,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_host_attacks(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    let Some(host) = trig.attacking_creature() else {
        return Vec::new();
    };
    vec![
        Effect::AddCounters {
            target: host,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        },
        Effect::Conditional {
            condition: Condition::HasCounters {
                object: host,
                kind: CounterKind::PlusOnePlusOne,
                at_least: 3,
            },
            then: Box::new(Effect::SacrificePermanent { target: trig.source }),
            otherwise: None,
        },
    ]
}

fn on_sacrificed(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    let basic_land = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC));
    vec![Effect::SearchLibrary {
        player: trig.controller,
        find: vec![SearchFor::up_to(2, basic_land, SearchTo::Battlefield { tapped: true })],
        different_names: false,
    }]
}
