// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Jackdaw Savior — `{2}{W}` 3/1 white Bird Cleric with Flying.
//! "Whenever this creature or another creature you control with flying dies,
//!  return another target creature card with lesser mana value from your
//!  graveyard to the battlefield."
//!
//! Two triggers: this creature needs no flying to see its own death, another
//! creature does.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    another_of_lesser_mana_value_than_the_dying, PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Jackdaw Savior");
    let bird = reg.interner_mut().intern("Bird");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);
    subtypes.0.insert(cleric);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    let dies = |id, trigger_condition| TriggeredAbilityDef {
        id,
        trigger_condition,
        intervening_if: None,
        effect: reanimate_target,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: vec![TargetRequirement {
            filter: TargetFilter::Card {
                zone: Zone::Graveyard(0),
                filter: ObjectFilter::creature(),
            }.owned_by(ControllerConstraint::You),
            count: TargetCount::Exactly(1),
            controller: Some(ControllerConstraint::You),
        }],
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(dies(1, TriggerCondition::SelfDies))
            .with_triggered_ability(dies(2, TriggerCondition::ZoneChange {
                filter: ObjectFilter::creature()
                    .with_keyword(KeywordAbility::Flying)
                    .controlled_by(ControllerConstraint::You)
                    .excluding_source(),
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            }))
            .with_trigger_targets(1, another_of_lesser_mana_value_than_the_dying)
            .with_trigger_targets(2, another_of_lesser_mana_value_than_the_dying),
    )
}

fn reanimate_target(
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
    vec![Effect::ReturnFromGraveyardToBattlefield { target: *id }]
}
