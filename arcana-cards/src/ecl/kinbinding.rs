// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kinbinding — `{3}{W}{W}` enchantment.
//! "Creatures you control get +X/+X, where X is the number of creatures that
//! entered the battlefield under your control this turn."
//! "At the beginning of combat on your turn, create a 1/1 green and white
//! Kithkin creature token."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kinbinding");
    reg.interner_mut().intern("Kithkin");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump_dynamic(
                NULL_OBJECT_ID,
                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                kinbinding_bonus,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::PhaseBegins {
                    phase: Phase::Combat,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: create_kithkin,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn kinbinding_bonus(state: &GameState, source: ObjectId) -> (i32, i32) {
    let Some(you) = state.objects.get(source).map(|o| o.controller) else {
        return (0, 0);
    };
    let n = script::entered_this_turn_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        you,
    ) as i32;
    (n, n)
}

fn create_kithkin(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let kithkin = reg.interner().lookup("Kithkin").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(kithkin);
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: kithkin,
            colors: ColorSet::green() | ColorSet::white(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: Vec::new(),
            abilities: Vec::new(),
        },
    }]
}
