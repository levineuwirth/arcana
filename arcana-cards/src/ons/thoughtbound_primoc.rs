// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Thoughtbound Primoc — `{2}{R}` Creature — Bird Beast 2/3.
//!
//! Flying
//! At the beginning of your upkeep, if a player controls more Wizards than each
//! other player, the player who controls the most Wizards gains control of this
//! creature.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Thoughtbound Primoc");
    let bird = reg.interner_mut().intern("Bird");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);
    subtypes.0.insert(beast);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::Upkeep,
                whose: ControllerConstraint::You,
            },
            intervening_if: Some(if_a_player_has_the_most_wizards),
            effect: gain_control_most_wizards,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn with_the_most_wizards(s: &GameState, reg: &CardRegistry) -> Option<PlayerId> {
    let wizards = script::subtype_filter(reg, "Wizard").controlled_by(ControllerConstraint::You);
    script::the_player_with_the_most(s, |p| script::count_matching(s, &wizards, p) as i32)
}

/// "if a player controls more Wizards than each other player"
fn if_a_player_has_the_most_wizards(s: &GameState, _: ObjectId, _: PlayerId, reg: &CardRegistry) -> bool {
    with_the_most_wizards(s, reg).is_some()
}

/// "…the player who controls the most Wizards gains control of this creature."
fn gain_control_most_wizards(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let Some(them) = with_the_most_wizards(state, reg) else { return Vec::new(); };
    vec![Effect::ChangeControl { target: trig.source, new_controller: them }]
}
