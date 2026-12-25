// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sazh Katzroy — `{3}{G}` legendary 3/3 Human Pilot.
//! ETB: you may search your library for a Bird or basic land card to hand.
//! Whenever it attacks, put a +1/+1 counter on target creature, then double
//! its +1/+1 counters.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::mana::ManaCost;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    listed_subtype, CardId, ColorSet, CounterKind, PtValue, SmallString, SubtypeSet,
    SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sazh Katzroy");
    let human = reg.interner_mut().intern("Human");
    let pilot = reg.interner_mut().intern("Pilot");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(pilot);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_tutor,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: attack_counter_double,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement::target_creature()],
            }),
    )
}

const BIRD: SmallString = listed_subtype("Bird");

/// A Changeling card is a Bird in every zone (CR 702.73a).
fn is_bird_or_basic_land(obj: &GameObject, _state: &GameState) -> bool {
    let chars = &obj.characteristics;
    (chars.types.is_land() && chars.supertypes.is_basic())
        || chars.subtypes.contains(BIRD)
        || chars.every_creature_type
        || chars.keywords.contains(&KeywordAbility::Changeling)
}

fn etb_tutor(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::TutorToHand {
            player: trig.controller,
            filter: ObjectFilter {
                custom: Some(is_bird_or_basic_land),
                ..ObjectFilter::default()
            },
            reveal: true,
        }),
        otherwise: None,
    }]
}

fn attack_counter_double(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    let id: ObjectId = *id;
    // Current +1/+1 counters before this effect; after adding one we have
    // (current + 1); doubling means adding another (current + 1).
    let current = state
        .objects
        .get(id)
        .map_or(0, |o| o.count_counters(CounterKind::PlusOnePlusOne));
    vec![
        Effect::AddCounters {
            target: id,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        },
        Effect::AddCounters {
            target: id,
            kind: CounterKind::PlusOnePlusOne,
            count: current + 1,
        },
    ]
}
