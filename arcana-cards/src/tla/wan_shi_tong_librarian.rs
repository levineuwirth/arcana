// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Wan Shi Tong, Librarian — `{X}{U}{U}` 1/1 Legendary Bird Spirit with flash,
//! flying and vigilance.
//! "When Wan Shi Tong enters, put X +1/+1 counters on him. Then draw half X
//! cards, rounded down.
//! Whenever an opponent searches their library, put a +1/+1 counter on Wan Shi
//! Tong and draw a card."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Wan Shi Tong, Librarian");
    let bird = reg.interner_mut().intern("Bird");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);
    subtypes.0.insert(spirit);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![
            KeywordAbility::Flash,
            KeywordAbility::Flying,
            KeywordAbility::Vigilance,
        ],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: counters_then_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(opponent_searches_their_library),
                intervening_if: None,
                effect: counter_and_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// X for an enters ability (CR 107.3m): the value chosen for the spell that
/// became `permanent`, and 0 if none did or its cost had no {X}. A spell's mana
/// value counts the X chosen for it (CR 202.3e), also once it has left the
/// stack, so X is what the mana value holds beyond the rest of the cost. A
/// copy of a spell has the X of the spell it copies (CR 707.10).
fn x_of_the_spell(state: &GameState, permanent: ObjectId) -> u32 {
    let mut spell = state.event_log.iter().rev().find_map(|event| match event {
        GameEvent::ZoneChange { object_id, from: Zone::Stack, new_id, .. }
            if *new_id == permanent =>
        {
            Some(*object_id)
        }
        _ => None,
    });
    while let Some(id) = spell {
        let Some(object) = state.object_or_lki(id) else { return 0 };
        let Some(cost) = object.characteristics.mana_cost.as_ref() else { return 0 };
        let printed = cost.mana_value();
        let each = cost.mana_value_with_x(1).saturating_sub(printed);
        if each == 0 {
            return 0;
        }
        let x = state.mana_value_of(object).saturating_sub(printed) / each;
        if x > 0 {
            return x;
        }
        // A copy's own id has no record of X; the copied spell's has.
        spell = state.event_log.iter().rev().find_map(|event| match event {
            GameEvent::CopyCreated { object_id, copying } if *object_id == id => Some(*copying),
            _ => None,
        });
    }
    0
}

fn counters_then_draw(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let x = x_of_the_spell(state, trig.source);
    let mut effects = Vec::new();
    if x > 0 {
        effects.push(Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: x,
        });
    }
    if x / 2 > 0 {
        effects.push(Effect::DrawCards {
            player: trig.controller,
            count: x / 2,
        });
    }
    effects
}

fn opponent_searches_their_library(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SearchedLibrary { searching_player, library_owner } = event else {
        return false;
    };
    searching_player == library_owner
        && state
            .object_or_lki(source)
            .is_some_and(|tong| tong.controller != *searching_player)
}

fn counter_and_draw(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        },
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
    ]
}
