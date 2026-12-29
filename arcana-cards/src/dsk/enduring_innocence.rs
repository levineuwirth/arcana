// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Enduring Innocence — `{1}{W}{W}` Enchantment Creature — Sheep Glimmer 2/1.
//!
//! Lifelink
//! Whenever one or more other creatures you control with power 2 or less enter,
//! draw a card. This ability triggers only once each turn.
//! When Enduring Innocence dies, if it was a creature, return it to the
//! battlefield under its owner's control. It's an enchantment.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Enduring Innocence");
    let sheep = reg.interner_mut().intern("Sheep");
    let glimmer = reg.interner_mut().intern("Glimmer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(sheep);
    subtypes.0.insert(glimmer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Lifelink],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You)
                        .with_max_power(2)
                        .excluding_source(),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: draw_card,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::OncePerTurn,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfDies,
                intervening_if: Some(if_it_was_a_creature),
                effect: return_self,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "if it was a creature"
fn if_it_was_a_creature(s: &GameState, src: ObjectId, you: PlayerId, _: &CardRegistry) -> bool {
    script::was(s, src, &ObjectFilter::creature(), you)
}

fn draw_card(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: trig.controller,
        count: 1,
    }]
}

fn return_self(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    let Some(id) = trig.dying_object() else { return Vec::new(); };
    vec![Effect::ReturnFromGraveyardAs {
        target: id,
        controller: None,
        tapped: false,
        transformed: false,
        counters: Vec::new(),
        // "It's an enchantment. (It's not a creature.)"
        becomes: vec![Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_card_types(
                NULL_OBJECT_ID, NULL_OBJECT_ID, TypeLine::ENCHANTMENT.into(), Duration::Permanent),
        }],
    }]
}
