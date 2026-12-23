// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kalonian Twingrove — `{5}{G}` */* Treefolk Warrior.
//!
//! * Kalonian Twingrove's power and toughness are each equal to the number of
//!   Forests you control. (A printed static.)
//! * When this creature enters, create a green Treefolk Warrior creature token
//!   with "This token's power and toughness are each equal to the number of
//!   Forests you control." (The token has the same static.)

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SmallString, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kalonian Twingrove");
    // A token is named for all its subtypes, as printed (CR 111.4).
    let _ = reg.interner_mut().intern("Treefolk Warrior");
    let treefolk = reg.interner_mut().intern("Treefolk");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(treefolk);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    let forest = reg.interner_mut().intern("Forest");
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![forests_you_control(forest)])
            .with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: etb_make_treefolk,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn etb_make_treefolk(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let treefolk = reg.interner().lookup("Treefolk").unwrap_or_default();
    let warrior = reg.interner().lookup("Warrior").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(treefolk);
    subtypes.0.insert(warrior);
    let forest = reg.interner().lookup("Forest").unwrap_or_default();
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: reg.interner().lookup("Treefolk Warrior")
                .expect("Treefolk Warrior interned during register()"),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Star),
            toughness: Some(PtValue::Star),
            keywords: vec![],
            abilities: vec![],
        }
        .with_static(vec![forests_you_control(forest)]),
    }]
}

/// "Power and toughness are each equal to the number of Forests you control."
fn forests_you_control(forest: SmallString) -> ContinuousEffect {
    ContinuousEffect::self_pt_from_match(
        NULL_OBJECT_ID,
        ObjectFilter::permanent()
            .with_subtype_sym(forest)
            .controlled_by(ControllerConstraint::You),
        Duration::WhileSourceOnBattlefield,
    )
}
