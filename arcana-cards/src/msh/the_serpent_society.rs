// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Serpent Society — `{1}{B}{G}` 3/4 Legendary Creature — Human Snake Villain.
//! Deathtouch.
//! "Ward—Get five poison counters."
//! "Whenever another creature you control with deathtouch dies, each opponent sacrifices a
//! nontoken creature of their choice."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Serpent Society");
    let human = reg.interner_mut().intern("Human");
    let snake = reg.interner_mut().intern("Snake");
    let villain = reg.interner_mut().intern("Villain");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(snake);
    subtypes.0.insert(villain);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Deathtouch],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            // CR 702.21a — Ward—Get five poison counters.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfBecomesTarget {
                    caster: ControllerConstraint::Opponent,
                },
                intervening_if: None,
                effect: ward_five_poison,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(another_deathtouch_dies),
                intervening_if: None,
                effect: deathtouch_dies_edict,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn ward_five_poison(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::BecomesTarget {
        source: targeting_id,
        controller: caster,
        ..
    } = &trig.trigger_event
    else {
        return Vec::new();
    };
    vec![Effect::May {
        player: *caster,
        then: Box::new(Effect::GivePlayerCounters {
            player: *caster,
            kind: CounterKind::Poison,
            count: 5,
        }),
        otherwise: Some(Box::new(Effect::Counter {
            target: *targeting_id,
        })),
    }]
}

fn deathtouch_dies_edict(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::creature().nontoken();
    let steps: Vec<Effect> = script::opponents(state, trig.controller)
        .into_iter()
        .filter(|&p| state.player(p).is_alive())
        .map(|p| Effect::Sacrifice {
            player: p,
            filter: filter.clone(),
            count: 1,
        })
        .collect();
    if steps.is_empty() {
        Vec::new()
    } else {
        vec![Effect::Sequence(steps)]
    }
}

fn another_deathtouch_dies(ev: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    let GameEvent::Dies { object_id } = ev else {
        return false;
    };
    if *object_id == source {
        return false;
    }
    let (Some(src), Some(dead)) = (state.object_or_lki(source), state.object_or_lki(*object_id))
    else {
        return false;
    };
    let chars = state
        .last_known_characteristics(*object_id)
        .unwrap_or(&dead.characteristics);
    dead.controller == src.controller
        && chars.types.is_creature()
        && chars.keywords.contains(&KeywordAbility::Deathtouch)
}
