// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Lyra, Tolarian Archangel — `{1}{U}{U}` 3/3 legendary blue Angel Wizard.
//! Flying
//! At the beginning of each end step, if you've drawn three or more cards this
//! turn, create a 3/3 blue Angel creature token with flying.
//! {3}{U}{U}: Until end of turn, whenever Lyra deals combat damage to a player,
//! draw two cards.

use arcana_core::effects::{Effect, FloatingUntil, KeywordAbility, TokenDefinition};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{
    CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Lyra, Tolarian Archangel");
    let angel = reg.interner_mut().intern("Angel");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(angel);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: Some(if_drawn_three_this_turn),
                effect: create_angel_token,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{3}{U}{U}: Until end of turn, whenever Lyra deals combat damage to a player, draw two cards.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{3}{U}{U}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: schedule_combat_damage_draw,
            }),
    )
}

fn if_drawn_three_this_turn(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    script::cards_drawn_this_turn(state, you) >= 3
}

fn create_angel_token(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let angel = reg
        .interner()
        .lookup("Angel")
        .expect("Angel interned during register()");
    let mut token_subtypes = SubtypeSet::default();
    token_subtypes.0.insert(angel);
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: angel,
            colors: ColorSet::blue(),
            types: TypeLine::CREATURE.into(),
            subtypes: token_subtypes,
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            keywords: vec![KeywordAbility::Flying],
            abilities: Vec::new(),
        },
    }]
}

fn self_deals_combat_damage_to_player(
    event: &GameEvent,
    _state: &GameState,
    source: ObjectId,
) -> bool {
    matches!(
        event,
        GameEvent::DamageDealt {
            source: dmg_src,
            target: DamageTarget::Player(_),
            amount,
            is_combat: true,
        } if *dmg_src == source && *amount > 0
    )
}

fn draw_two_cards(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: trig.controller,
        count: 2,
    }]
}

fn schedule_combat_damage_draw(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ScheduleFloatingTrigger {
        source: ctx.source,
        controller: ctx.controller,
        condition: TriggerCondition::Custom(self_deals_combat_damage_to_player),
        effect: draw_two_cards,
        until: FloatingUntil::EndOfTurn,
    }]
}
