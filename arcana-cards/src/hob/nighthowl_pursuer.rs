// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nighthowl Pursuer — `{B}` 1/1 Wolf.
//! Menace.
//! "Ferocious — Whenever this creature attacks while you control a creature
//! with power 4 or greater, this creature gets +2/+2 until end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nighthowl Pursuer");
    let wolf = reg.interner_mut().intern("Wolf");

    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wolf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(self_attacks_while_ferocious),
            intervening_if: None,
            effect: pump_self_plus_two,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn self_attacks_while_ferocious(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::CreatureAttacks { attacker, .. } = event else {
        return false;
    };
    if *attacker != source {
        return false;
    }
    let Some(ctrl) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    state.objects.objects_in_zone(Zone::Battlefield).any(|o| {
        o.controller == ctrl
            && state.is_creature_now(o.id)
            && state.computed_power(o.id).is_some_and(|p| p >= 4)
    })
}

fn pump_self_plus_two(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Pump {
        target: trig.source,
        power: 2,
        toughness: 2,
        duration: Duration::EndOfTurn,
        keywords: Vec::new(),
    }]
}
