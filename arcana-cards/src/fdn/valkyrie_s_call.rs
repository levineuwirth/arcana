// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Valkyrie's Call — `{3}{W}{W}` enchantment.
//! "Whenever a nontoken, non-Angel creature you control dies, return
//! that card to the battlefield under its owner's control with a
//! +1/+1 counter on it. It has flying and is an Angel in addition to
//! its other types."
//!
//! "Non-Angel" reads the creature as it last existed on the battlefield.
//! Flying and the Angel type are carried by the return (`becomes`), since
//! the card is a new object there (CR 400.7); so a creature this has
//! returned is an Angel and does not return again.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Valkyrie's Call");
    let angel = reg.interner_mut().intern("Angel");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You)
                        .nontoken()
                        .without_subtype_sym(angel),
                    from: Some(Zone::Battlefield),
                    to: Zone::Graveyard(0),
                },
                intervening_if: None,
                effect: valkyrie_raise,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…return that card to the battlefield under its owner's control
/// with a +1/+1 counter on it. It has flying and is an Angel in addition to
/// its other types."
fn valkyrie_raise(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(id) = trig.dying_object() else { return Vec::new(); };
    let mut angel = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Angel") { angel.0.insert(sym); }
    vec![Effect::ReturnFromGraveyardAs {
        target: id,
        controller: None,
        tapped: false,
        transformed: false,
        counters: vec![(CounterKind::PlusOnePlusOne, 1)],
        // What it has and is for as long as it is that permanent.
        becomes: vec![
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::grant_keyword(
                    NULL_OBJECT_ID, NULL_OBJECT_ID, KeywordAbility::Flying,
                    Duration::WhileSourceOnBattlefield),
            },
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::add_subtypes(
                    NULL_OBJECT_ID, NULL_OBJECT_ID, angel,
                    Duration::WhileSourceOnBattlefield),
            },
        ],
    }]
}
