// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Doran, Besieged by Time — `{1}{W}{B}{G}` 0/5 Legendary Treefolk Druid.
//! "Each creature spell you cast with toughness greater than its power costs
//! {1} less to cast.
//! Whenever a creature you control attacks or blocks, it gets +X/+X until end
//! of turn, where X is the difference between its power and toughness."

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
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
    let name = reg.interner_mut().intern("Doran, Besieged by Time");
    let treefolk = reg.interner_mut().intern("Treefolk");
    let druid = reg.interner_mut().intern("Druid");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(treefolk);
    subtypes.0.insert(druid);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{B}{G}").expect("valid cost")),
        colors: ColorSet::white() | ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::spell_cost_modifier(
                NULL_OBJECT_ID,
                ObjectFilter {
                    custom: Some(toughness_exceeds_power),
                    ..ObjectFilter::creature()
                },
                ControllerConstraint::You,
                -1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(your_creature_attacks_or_blocks),
                intervening_if: None,
                effect: pump_by_difference,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// `spell` is the unnumbered object the engine prices a cast with, controlled
/// by the caster. It holds the printed values, so a `*` (CR 604.3: defined in
/// every zone) is read from the card being cast, found by its name; copies of
/// one card with one controller have the same value.
fn toughness_exceeds_power(spell: &GameObject, state: &GameState) -> bool {
    let printed = &spell.characteristics;
    if let (Some(PtValue::Fixed(power)), Some(PtValue::Fixed(toughness))) =
        (printed.power, printed.toughness)
    {
        return toughness > power;
    }
    state
        .objects
        .iter()
        .filter(|o| !o.zone.is_battlefield() && o.characteristics.name == printed.name)
        .min_by_key(|o| (o.controller != spell.controller, o.id))
        .and_then(|o| state.computed_power(o.id).zip(state.computed_toughness(o.id)))
        .is_some_and(|(power, toughness)| toughness > power)
}

/// The creature `event` declares as an attacker or a blocker.
fn attacker_or_blocker(event: &GameEvent) -> Option<ObjectId> {
    match event {
        GameEvent::CreatureAttacks { attacker, .. } => Some(*attacker),
        GameEvent::CreatureBlocks { blocker, .. } => Some(*blocker),
        _ => None,
    }
}

fn your_creature_attacks_or_blocks(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let Some(creature) = attacker_or_blocker(event).and_then(|id| state.object_or_lki(id)) else {
        return false;
    };
    state
        .object_or_lki(source)
        .is_some_and(|doran| doran.controller == creature.controller)
}

fn pump_by_difference(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(id) = attacker_or_blocker(&trig.trigger_event) else {
        return Vec::new();
    };
    if script::on_battlefield(state, id, 1) == 0 {
        return Vec::new();
    }
    let x = (script::power_of(state, id) - script::toughness_of(state, id)).abs();
    if x == 0 {
        return Vec::new();
    }
    vec![Effect::Pump {
        target: id,
        power: x,
        toughness: x,
        duration: Duration::EndOfTurn,
        keywords: vec![],
    }]
}
