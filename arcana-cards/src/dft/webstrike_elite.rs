// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Webstrike Elite — `{G}{G}` 3/3 Creature — Insect Archer.
//! "Reach"
//! "Cycling {X}{G}{G}"
//! "When you cycle this card, destroy up to one target artifact or enchantment
//! with mana value X."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::targets::{
    CmcCondition, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Webstrike Elite");
    let insect = reg.interner_mut().intern("Insect");
    let archer = reg.interner_mut().intern("Archer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);
    subtypes.0.insert(archer);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![
            KeywordAbility::Reach,
            KeywordAbility::Cycling(ManaCost::parse("{X}{G}{G}").expect("valid cost")),
        ],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(self_cycled),
                intervening_if: None,
                effect: destroy_artifact_or_enchantment,
                trigger_zones: vec![Zone::Hand(0)],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(ObjectFilter::permanent().with_types_any(
                        TypeLine(TypeLine::ARTIFACT | TypeLine::ENCHANTMENT),
                    )),
                    count: TargetCount::UpTo(1),
                    controller: None,
                }],
            })
            .with_trigger_targets(1, narrow_to_cycling_x),
    )
}

fn self_cycled(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::Discarded { object_id, .. } if *object_id == source)
        && state.stack.iter().any(|e| {
            e.source == source && matches!(e.kind, StackEntryKind::ActivatedAbility { .. })
        })
}

fn narrow_to_cycling_x(
    state: &GameState,
    trig: &PendingTrigger,
    requirements: &mut Vec<TargetRequirement>,
) {
    let x = state
        .stack
        .iter()
        .rev()
        .find(|e| {
            e.source == trig.source && matches!(e.kind, StackEntryKind::ActivatedAbility { .. })
        })
        .and_then(|e| e.x_value)
        .unwrap_or(0);
    if let Some(req) = requirements.first_mut() {
        if let TargetFilter::Permanent(filter) = &mut req.filter {
            filter.cmc_condition = Some(CmcCondition::Eq(x));
        }
    }
}

fn destroy_artifact_or_enchantment(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
