// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Wingnut, Bat on the Belfry — `{1}{R}` 1/2 Legendary Bat Mutant with
//! Menace.
//! "Alliance — Whenever another creature you control enters, Wingnut
//! gains your choice of flying, menace, or haste until end of turn."
//! "Whenever Wingnut attacks, each other attacking creature gets +1/+0
//! until end of turn."
//!
//! Menace is a base keyword (Alliance is a trigger-naming label, not a
//! standalone keyword).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Wingnut, Bat on the Belfry");
    let bat = reg.interner_mut().intern("Bat");
    let mutant = reg.interner_mut().intern("Mutant");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bat);
    subtypes.0.insert(mutant);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You).excluding_source(),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: alliance_gain_keyword,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: pump_other_attackers,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn alliance_gain_keyword(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![script::gain_your_choice(trig.controller, &[trig.source], &[
        ("Flying", KeywordAbility::Flying),
        ("Menace", KeywordAbility::Menace),
        ("Haste", KeywordAbility::Haste),
    ])]
}

/// Each other attacking creature, whoever controls it.
fn pump_other_attackers(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let attacking = ObjectFilter::creature().attacking_only();
    script::ids_matching(state, &attacking, trig.controller).into_iter()
        .filter(|id| *id != trig.source)
        .map(|target| Effect::Pump { target, power: 1, toughness: 0, duration: Duration::EndOfTurn, keywords: vec![] })
        .collect()
}
