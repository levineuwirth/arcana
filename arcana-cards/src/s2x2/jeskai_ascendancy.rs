// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Jeskai Ascendancy — `{U}{R}{W}` enchantment.
//! "Whenever you cast a noncreature spell, creatures you control get +1/+1 until end of turn. Untap those creatures."
//! "Whenever you cast a noncreature spell, you may draw a card. If you do, discard a card."

use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Jeskai Ascendancy");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}{R}{W}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::red() | ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    let noncreature = ObjectFilter::new().without_types(TypeLine::CREATURE.into());
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(noncreature.clone()),
                    caster: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: pump_and_untap_team,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(noncreature),
                    caster: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: may_loot,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn pump_and_untap_team(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let creatures = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        trig.controller,
    );
    if creatures.is_empty() {
        return Vec::new();
    }
    vec![
        Effect::ForEach {
            targets: creatures.clone(),
            effect: Box::new(Effect::Pump {
                target: NULL_OBJECT_ID,
                power: 1,
                toughness: 1,
                duration: Duration::EndOfTurn,
                keywords: Vec::new(),
            }),
        },
        Effect::ForEach {
            targets: creatures,
            effect: Box::new(Effect::Untap {
                target: NULL_OBJECT_ID,
            }),
        },
    ]
}

fn may_loot(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::DrawCards {
                player: trig.controller,
                count: 1,
            },
            Effect::Discard {
                player: trig.controller,
                count: 1,
                choice: DiscardChoice::ControllerChooses,
            },
        ])),
        otherwise: None,
    }]
}
