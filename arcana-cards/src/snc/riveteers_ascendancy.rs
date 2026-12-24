// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Riveteers Ascendancy — `{B}{R}{G}` enchantment (Streets of New Capenna).
//! "Whenever you sacrifice a creature, you may return target creature card
//! with lesser mana value from your graveyard to the battlefield tapped.
//! Do this only once each turn."
//!
//! GAP: "Do this only once each turn" lets the ability trigger until a card is
//! returned. `OncePerTurn` stops at the first trigger, so declining uses up the
//! turn.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    lesser_mana_value_than_the_sacrificed, PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Riveteers Ascendancy");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}{R}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::red() | ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Sacrificed {
                    filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                },
                intervening_if: None,
                effect: return_lesser_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::OncePerTurn,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::creature(),
                    }.owned_by(ControllerConstraint::You),
                    count: TargetCount::Exactly(1),
                    controller: Some(ControllerConstraint::You),
                }],
            },
        )
        .with_trigger_targets(1, lesser_mana_value_than_the_sacrificed),
    )
}

/// "…you may return target creature card … to the battlefield tapped."
fn return_lesser_creature(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let TargetChoice::Object(id) = target else {
        return Vec::new();
    };
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::ReturnFromGraveyardAs {
            target: *id, controller: None, tapped: true, transformed: false, counters: vec![],
            becomes: Vec::new(),
        }),
        otherwise: None,
    }]
}
