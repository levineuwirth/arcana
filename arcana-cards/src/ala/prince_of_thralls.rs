// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Prince of Thralls — `{4}{U}{B}{B}{R}` 7/7 blue-black-red Demon.
//! "Whenever a permanent an opponent controls is put into a graveyard, put
//! that card onto the battlefield under your control unless that opponent
//! pays 3 life."
//!
//! The opponent who controlled the permanent is asked to pay; the card comes
//! back under your control if they do not.

use arcana_core::actions::OptionalPaymentKind;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Prince of Thralls");
    let demon = reg.interner_mut().intern("Demon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(demon);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}{B}{B}{R}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(7)),
        toughness: Some(PtValue::Fixed(7)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::ZoneChange {
                // A token leaves no card to put onto the battlefield.
                filter: ObjectFilter::permanent()
                    .nontoken()
                    .controlled_by(ControllerConstraint::Opponent),
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            },
            intervening_if: None,
            effect: on_opponent_permanent_dies,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn on_opponent_permanent_dies(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(id) = trig.dying_object() else {
        return Vec::new();
    };
    // "That opponent" is whoever controlled the permanent as it left.
    let Some(opponent) = state.object_or_lki(id).map(|o| o.controller) else {
        return Vec::new();
    };
    vec![Effect::OptionalPayment {
        chooser: opponent,
        cost: OptionalPaymentKind::Life(3),
        then: Box::new(Effect::Sequence(vec![])),
        else_effect: Some(Box::new(Effect::ReturnFromGraveyardAs {
            target: id,
            controller: Some(trig.controller),
            tapped: false,
            transformed: false,
            counters: Vec::new(),
            becomes: Vec::new(),
        })),
    }]
}
