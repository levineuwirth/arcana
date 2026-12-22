// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hive Mind Coprocessor — `{4}{B}` 4/4 Artifact Creature — Borg.
//! `Artifact creatures you control have "Whenever this creature deals combat
//! damage to a player, you may pay 1 life. If you do, draw a card."`

use arcana_core::actions::OptionalPaymentKind;
use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
    GRANTED_TRIGGER_ID_BASE,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hive Mind Coprocessor");
    let borg = reg.interner_mut().intern("Borg");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(borg);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    let granted_trigger = TriggeredAbilityDef {
        id: GRANTED_TRIGGER_ID_BASE + 1,
        trigger_condition: TriggerCondition::Custom(self_deals_combat_damage_to_player),
        intervening_if: None,
        effect: on_combat_damage_pay_life_draw,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_grant_triggered(
            NULL_OBJECT_ID,
            ObjectFilter::new()
                .with_types(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE))
                .controlled_by(ControllerConstraint::You),
            granted_trigger,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn self_deals_combat_damage_to_player(
    event: &GameEvent,
    _state: &GameState,
    source: ObjectId,
) -> bool {
    matches!(
        event,
        GameEvent::DamageDealt {
            source: dmg_src,
            target: DamageTarget::Player(_),
            amount,
            is_combat: true,
        } if *dmg_src == source && *amount > 0
    )
}

fn on_combat_damage_pay_life_draw(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::OptionalPayment {
        chooser: trig.controller,
        cost: OptionalPaymentKind::Life(1),
        then: Box::new(Effect::DrawCards {
            player: trig.controller,
            count: 1,
        }),
        else_effect: None,
    }]
}
