// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Seven of Nine, Unassimilated — `{1}{U}` 0/4 Legendary Artifact Creature — Human Officer.
//! "At the beginning of your first main phase, draw a card. Then discard a card
//! unless you control five or more differently named lands.
//! {6}{U}: Seven of Nine's base power and toughness become 7/9. Activate only
//! if you control seven or more differently named lands."

use std::collections::HashSet;

use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::types::{
    CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Seven of Nine, Unassimilated");
    let human = reg.interner_mut().intern("Human");
    let officer = reg.interner_mut().intern("Officer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(officer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::PhaseBegins {
                    phase: Phase::PreCombatMain,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: first_main_loot_or_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{6}{U}: Seven of Nine's base power and toughness become 7/9. \
                       Activate only if you control seven or more differently named lands."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{6}{U}").expect("valid cost"),
                    activation_condition: Some(if_seven_differently_named_lands),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: set_seven_nine,
            }),
    )
}

fn differently_named_lands(state: &GameState, you: PlayerId) -> u32 {
    let mut names = HashSet::new();
    for obj in state.objects.objects_in_zone(Zone::Battlefield) {
        if obj.controller == you {
            if let Some(c) = state.characteristics_view(obj.id) {
                if c.types.is_land() && c.name != 0 {
                    names.insert(c.name);
                }
            }
        }
    }
    names.len() as u32
}

fn first_main_loot_or_draw(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = vec![Effect::DrawCards {
        player: trig.controller,
        count: 1,
    }];
    if differently_named_lands(state, trig.controller) < 5 {
        effects.push(Effect::Discard {
            player: trig.controller,
            count: 1,
            choice: DiscardChoice::ControllerChooses,
        });
    }
    effects
}

fn if_seven_differently_named_lands(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    differently_named_lands(state, you) >= 7
}

fn set_seven_nine(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::SetBasePT {
        target: ctx.source,
        power: 7,
        toughness: 9,
        duration: Duration::Permanent,
    }]
}
