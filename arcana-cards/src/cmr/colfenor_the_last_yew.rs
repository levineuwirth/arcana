// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Colfenor, the Last Yew — `{3}{W}{B}{G}` 3/7 Legendary Treefolk Shaman.
//!
//! * Vigilance, Reach.
//! * Whenever Colfenor or another creature you control dies, return up to
//!   one other target creature card with lesser toughness from your
//!   graveyard to your hand. (ZoneChange: a creature you control →
//!   graveyard, which covers both Colfenor and another. Returns up to one
//!   targeted creature card from the controller's graveyard. GAP: the
//!   "lesser toughness [than the creature that died]" constraint is a
//!   per-trigger dynamic comparison that no static ObjectFilter can
//!   express, so the target filter is over-permissive on toughness.)

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::state::GameState;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Colfenor, the Last Yew");
    let treefolk = reg.interner_mut().intern("Treefolk");
    let shaman = reg.interner_mut().intern("Shaman");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(treefolk);
    subtypes.0.insert(shaman);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(7)),
        keywords: vec![KeywordAbility::Vigilance, KeywordAbility::Reach],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::ZoneChange {
                filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            },
            intervening_if: None,
            effect: return_creature,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Card {
                    zone: Zone::Graveyard(0),
                    filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                },
                count: TargetCount::UpTo(1),
                controller: None,
            }],
        })
        .with_trigger_targets(1, another),
    )
}

/// "Other": not the card of the creature that died, which has a new id in the
/// graveyard (CR 400.7).
fn another(state: &GameState, trig: &PendingTrigger, requirements: &mut Vec<TargetRequirement>) {
    let card = state.event_log.iter().rev().find_map(|e| match e {
        GameEvent::ZoneChange { object_id, new_id, .. } if Some(*object_id) == trig.dying_object() => Some(*new_id),
        _ => None,
    });
    for r in requirements {
        if let TargetFilter::Card { filter, .. } = &mut r.filter { filter.not_object = card; }
    }
}

/// Return up to one target creature card from your graveyard to hand.
fn return_creature(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    vec![Effect::ReturnFromGraveyardToHand { target: *id }]
}
