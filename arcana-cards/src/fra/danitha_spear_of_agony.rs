// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Danitha, Spear of Agony — `{2}{B}` 2/2 Legendary Creature — Human Knight.
//! First strike. Whenever you cast a spell that targets an opponent or a
//! creature an opponent controls, put a +1/+1 counter on Danitha.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Danitha, Spear of Agony");
    let human = reg.interner_mut().intern("Human");
    let knight = reg.interner_mut().intern("Knight");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(knight);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::FirstStrike],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(cast_targeting_opponent_or_creature),
            intervening_if: None,
            effect: add_counter,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn cast_targeting_opponent_or_creature(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SpellCast {
        controller,
        targets,
        ..
    } = event
    else {
        return false;
    };
    let Some(you) = state.objects.get(source).map(|o| o.controller) else {
        return false;
    };
    if *controller != you {
        return false;
    }
    targets.targets.iter().any(|choice| match choice {
        TargetChoice::Player(p) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => {
            *p != you
        }
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => {
            state.objects.get(*id).is_some_and(|o| {
                o.zone.is_battlefield() && o.controller != you && state.is_creature_now(*id)
            })
        }
    })
}

fn add_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: trig.source,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
