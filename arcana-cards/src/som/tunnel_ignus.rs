// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tunnel Ignus — `{1}{R}` Creature — Elemental 2/1.
//!
//! Whenever a land enters under an opponent's control, if that player had
//! another land enter the battlefield under their control this turn, this
//! creature deals 3 damage to that player.

use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tunnel Ignus");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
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
                trigger_condition: TriggerCondition::Custom(an_opponents_second_land_enters),
                intervening_if: None,
                effect: deal_damage_to_opponent,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "Whenever a land enters under an opponent's control, if that player had
/// another land enter the battlefield under their control this turn".
fn an_opponents_second_land_enters(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    let GameEvent::EntersBattlefield { object_id, .. } = event else { return false };
    let land = ObjectFilter::permanent().with_types(TypeLine::LAND.into());
    let theirs = land.clone().controlled_by(ControllerConstraint::Opponent);
    script::matches_filter(s, *object_id, &theirs, src) && {
        let them = script::target_controller(s, *object_id, 0);
        script::entered_this_turn_matching(s, &land.controlled_by(ControllerConstraint::You), them) >= 2
    }
}

fn deal_damage_to_opponent(state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    let Some(land) = trig.entering_object() else { return Vec::new(); };
    let them = script::target_controller(state, land, PlayerId::MAX);
    if them == PlayerId::MAX { return Vec::new(); }
    vec![Effect::DealDamage { target: DamageTarget::Player(them), amount: 3, source: trig.source }]
}
