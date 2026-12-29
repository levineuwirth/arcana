// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Xira, the Golden Sting — `{1}{B}{R}{G}` Legendary Creature — Insect Assassin
//! 3/3.
//!
//! Flying, haste
//! Whenever Xira attacks, put an egg counter on another target creature without
//! an egg counter on it. When that creature dies, if it has an egg counter on
//! it, draw a card and create a 1/1 black Insect creature token with flying.

use arcana_core::effects::{DelayedWhen, Effect, KeywordAbility, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Xira, the Golden Sting");
    let insect = reg.interner_mut().intern("Insect");
    let assassin = reg.interner_mut().intern("Assassin");
    // Pre-intern the egg-counter name so the resolver's lookup succeeds.
    let egg = reg.interner_mut().intern("egg");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);
    subtypes.0.insert(assassin);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}{R}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::red() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Haste],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: put_egg_counter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(ObjectFilter {
                        lacks_counter: Some(CounterKind::Named(egg)),
                        ..ObjectFilter::creature().excluding_source()
                    }),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

fn put_egg_counter(_: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else { return Vec::new(); };
    let Some(egg) = reg.interner().lookup("egg") else { return Vec::new(); };
    vec![
        Effect::AddCounters { target: *id, kind: CounterKind::Named(egg), count: 1 },
        Effect::ScheduleDelayedEffectOn {
            source: *id,
            affected: *id,
            controller: trig.controller,
            when: DelayedWhen::ThisDies,
            effect: hatch,
        },
    ]
}

/// "When that creature dies, if it has an egg counter on it, draw a card and
/// create a 1/1 black Insect creature token with flying."
fn hatch(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let Some(egg) = reg.interner().lookup("egg") else { return Vec::new(); };
    let had_an_egg = trig.dying_object().and_then(|id| state.object_or_lki(id))
        .is_some_and(|o| o.has_counter(CounterKind::Named(egg)));
    if !had_an_egg { return Vec::new(); }
    let insect = reg.interner().lookup("Insect").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);
    vec![
        Effect::DrawCards { player: trig.controller, count: 1 },
        Effect::CreateToken {
            controller: trig.controller,
            token: TokenDefinition {
                name: insect,
                colors: ColorSet::black(),
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(PtValue::Fixed(1)),
                toughness: Some(PtValue::Fixed(1)),
                keywords: vec![KeywordAbility::Flying],
                abilities: vec![],
            },
        },
    ]
}
