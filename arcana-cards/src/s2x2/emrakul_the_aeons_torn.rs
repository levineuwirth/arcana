// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Emrakul, the Aeons Torn — `{15}` 15/15 Legendary Creature — Eldrazi (Double Masters 2022).
//! "This spell can't be countered.
//! When you cast this spell, take an extra turn after this one.
//! Flying, protection from spells that are one or more colors, annihilator 6
//! When Emrakul is put into a graveyard from anywhere, its owner shuffles their
//! graveyard into their library."

use arcana_core::effects::{Effect, KeywordAbility, ProtectionQuality};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Emrakul, the Aeons Torn");
    let eldrazi = reg.interner_mut().intern("Eldrazi");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(eldrazi);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{15}").expect("valid cost")),
        colors: ColorSet::colorless(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(15)),
        toughness: Some(PtValue::Fixed(15)),
        keywords: vec![
            KeywordAbility::Flying,
            KeywordAbility::Protection(ProtectionQuality::ColoredSpells),
            KeywordAbility::Annihilator(6),
        ],
        cant_be_countered: true,
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(on_self_cast),
                intervening_if: None,
                effect: take_extra_turn,
                trigger_zones: vec![Zone::Stack],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(on_self_put_into_graveyard),
                intervening_if: None,
                effect: shuffle_graveyard_into_library,
                trigger_zones: vec![Zone::Graveyard(0)],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_self_cast(event: &GameEvent, _state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::SpellCast { object_id, .. } if *object_id == source)
}

fn take_extra_turn(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ExtraTurn {
        player: trig.controller,
    }]
}

fn on_self_put_into_graveyard(event: &GameEvent, _state: &GameState, source: ObjectId) -> bool {
    matches!(
        event,
        GameEvent::ZoneChange { to, new_id, .. }
            if matches!(to, Zone::Graveyard(_)) && *new_id == source
    )
}

fn shuffle_graveyard_into_library(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let owner = state
        .object_or_lki(trig.source)
        .map(|o| o.owner)
        .unwrap_or(trig.controller);
    let gy = script::graveyard_ids_matching(state, &ObjectFilter::default(), owner, owner);
    let mut out = Vec::new();
    if !gy.is_empty() {
        out.push(Effect::ForEach {
            targets: gy,
            effect: Box::new(Effect::PutOnBottomOfLibrary {
                target: NULL_OBJECT_ID,
            }),
        });
    }
    out.push(Effect::Shuffle { player: owner });
    out
}
