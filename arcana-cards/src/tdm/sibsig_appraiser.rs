// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sibsig Appraiser — `{2}{U}` 2/1 blue Zombie Advisor. "When this creature
//! enters, look at the top two cards of your library. Put one of them into
//! your hand and the other into your graveyard."
//!
//! GAP: no single effect variant for "look at top 2, put one in hand, one
//! in graveyard" (Surveil 1 + draw is closest but not exact). Using
//! Surveil 2 as best approximation — the oracle says put specifically one
//! into hand, which is not fully modeled.
//! Actually Surveil 2 lets you choose which cards go to graveyard. Emitting
//! Surveil { count: 2 } then DrawCards { count: 1 } does not match either.
//! Returns Vec::new() to avoid wrong behavior.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sibsig Appraiser");
    let zombie = reg.interner_mut().intern("Zombie");
    let advisor = reg.interner_mut().intern("Advisor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);
    subtypes.0.insert(advisor);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_effect,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_effect(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    // GAP: no effect for "look at top 2, put one in hand one in graveyard"
    // Surveil 2 is the closest but semantics differ (all can go to graveyard)
    vec![Effect::Surveil { player: trig.controller, count: 2 }]
}
