// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Infernal Vessel — `{2}{B}` 2/1 black Human Cleric. "When this creature dies, if it
//! wasn't a Demon, return it to the battlefield under its owner's control with two
//! +1/+1 counters on it. It's a Demon in addition to its other types."
//!
//! "If it wasn't a Demon" reads what it was as it last existed on the
//! battlefield; the Demon type is carried by the return (`becomes`), since
//! the card is a new object there (CR 400.7).

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PlayerId, PtValue, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Infernal Vessel");
    let human = reg.interner_mut().intern("Human");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(cleric);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfDies,
                intervening_if: Some(was_no_demon),
                effect: on_dies,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "…if it wasn't a Demon…": as it last existed on the battlefield
/// (CR 603.10a). A creature with every creature type was a Demon.
fn was_no_demon(
    state: &GameState,
    source: ObjectId,
    _you: PlayerId,
    reg: &CardRegistry,
) -> bool {
    let Some(demon) = reg.interner().lookup("Demon") else { return false; };
    state
        .last_known_characteristics(source)
        .is_some_and(|c| !c.every_creature_type && !c.subtypes.contains(demon))
}

fn on_dies(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(id) = trig.dying_object() else { return Vec::new(); };
    let mut demon = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Demon") { demon.0.insert(sym); }
    vec![Effect::ReturnFromGraveyardAs {
        target: id,
        // "Under its owner's control."
        controller: None,
        tapped: false,
        transformed: false,
        counters: vec![(CounterKind::PlusOnePlusOne, 2)],
        // "It's a Demon in addition to its other types", for as long as it
        // is that permanent.
        becomes: vec![Effect::InstallContinuousEffect {
            effect: ContinuousEffect::add_subtypes(
                NULL_OBJECT_ID, NULL_OBJECT_ID, demon,
                Duration::WhileSourceOnBattlefield),
        }],
    }]
}
