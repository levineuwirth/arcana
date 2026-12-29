// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thijarian Witness — `{1}{G}` Creature — Alien Cleric 0/4.
//!
//! Flash
//! Bear Witness — Whenever another creature dies, if it was attacking or
//! blocking alone, exile it and investigate.

use arcana_core::conditions;
use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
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
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thijarian Witness");
    let alien = reg.interner_mut().intern("Alien");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(alien);
    subtypes.0.insert(cleric);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            // "another creature dies" — any creature moving battlefield→graveyard.
            trigger_condition: TriggerCondition::Custom(another_dies_fighting_alone),
            intervening_if: None,
            effect: bear_witness,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// "Whenever another creature dies, if it was attacking or blocking alone".
fn another_dies_fighting_alone(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    let GameEvent::ZoneChange { object_id, from: Zone::Battlefield, to: Zone::Graveyard(_), .. } = event
        else { return false };
    *object_id != src && script::was(s, *object_id, &ObjectFilter::creature(), 0)
        && conditions::was_attacking_or_blocking_alone(s, *object_id)
}

fn bear_witness(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    let Some(id) = trig.dying_object() else { return Vec::new(); };
    vec![
        Effect::ExileFromGraveyard { target: id },
        Effect::CreateCommodityToken { controller: trig.controller, kind: CommodityToken::Clue, count: 1 },
    ]
}
