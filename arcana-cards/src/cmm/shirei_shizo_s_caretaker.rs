// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Shirei, Shizo's Caretaker — `{4}{B}` Legendary Creature — Spirit 2/2.
//!
//! Whenever a creature with power 1 or less is put into your graveyard from the
//! battlefield, you may return that card to the battlefield at the beginning of
//! the next end step if Shirei is still on the battlefield.

use arcana_core::effects::{DelayedWhen, Effect};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Shirei, Shizo's Caretaker");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(a_small_creature_dies_to_your_graveyard),
                intervening_if: None,
                effect: on_creature_dies,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "Whenever a creature with power 1 or less is put into your graveyard from the
/// battlefield".
fn a_small_creature_dies_to_your_graveyard(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    let GameEvent::ZoneChange { object_id, from: Zone::Battlefield, to: Zone::Graveyard(owner), .. } = event
        else { return false };
    *owner == s.object_or_lki(src).map_or(PlayerId::MAX, |o| o.controller)
        && script::was(s, *object_id, &ObjectFilter::creature().with_max_power(1), *owner)
}

fn on_creature_dies(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    let GameEvent::ZoneChange { new_id, .. } = &trig.trigger_event else { return Vec::new(); };
    vec![Effect::ScheduleDelayedEffectOn {
        source: trig.source,
        affected: *new_id,
        controller: trig.controller,
        when: DelayedWhen::NextEndStep,
        effect: may_return_it,
    }]
}

/// "…you may return that card to the battlefield … if Shirei is still on the
/// battlefield."
fn may_return_it(state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    let Some(card) = trig.affected else { return Vec::new(); };
    if !script::still_on_battlefield(state, trig.source) { return Vec::new(); }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::ReturnFromGraveyardToBattlefield { target: card }),
        otherwise: None,
    }]
}
