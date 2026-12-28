// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Maeve, Insidious Singer — `{2}{U}{U}` 3/4 Legendary Creature — Siren.
//! `{2}{U}: Goad target creature. Whenever that creature attacks one of your opponents
//!  this turn, you draw a card.`
//! The goad lasts until your next turn (CR 701.15a). The rider is a floating trigger on
//! the goaded creature for the rest of this turn (`ScheduleFloatingTrigger`): each time it
//! attacks a player other than you, you draw a card.

use arcana_core::effects::{Effect, FloatingUntil};
use arcana_core::events::GameEvent;
use arcana_core::combat::DefendingEntity;
use arcana_core::triggers::{PendingTrigger, TriggerCondition};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Maeve, Insidious Singer");
    let siren = reg.interner_mut().intern("Siren");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(siren);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{U}: Goad target creature. Whenever that creature attacks one of your opponents this turn, you draw a card.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{U}").unwrap(),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: goad_creature,
            }),
    )
}

fn goad_creature(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let TargetChoice::Object(id) = target else {
        return Vec::new();
    };
    vec![
        Effect::Goad {
            target: *id,
            goader: ctx.controller,
            duration: Duration::UntilYourNextTurn(ctx.controller),
        },
        // "Whenever that creature attacks one of your opponents this turn":
        // watched from the creature, for the player who activated this.
        Effect::ScheduleFloatingTrigger {
            source: *id,
            controller: ctx.controller,
            condition: TriggerCondition::SelfAttacks,
            effect: draw_if_it_attacks_an_opponent,
            until: FloatingUntil::EndOfTurn,
        },
    ]
}

/// "… attacks one of your opponents … you draw a card": a player other than
/// you, not a planeswalker or a battle.
fn draw_if_it_attacks_an_opponent(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    match &trig.trigger_event {
        GameEvent::CreatureAttacks { defending: DefendingEntity::Player(p), .. }
            if *p != trig.controller =>
            vec![Effect::DrawCards { player: trig.controller, count: 1 }],
        _ => Vec::new(),
    }
}
