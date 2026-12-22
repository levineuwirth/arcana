// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kiora of Salt and Sand — `{1}{G}{U}` 2/4 legendary green/blue Merfolk Noble.
//! Whenever you attack, if you've activated a loyalty ability this turn, untap
//! target attacking creature. It can't be blocked this turn.
//! Planeswalkers you control have "[-8]: Create an 8/8 blue Leviathan creature
//! token with hexproof."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kiora of Salt and Sand");
    let merfolk = reg.interner_mut().intern("Merfolk");
    let noble = reg.interner_mut().intern("Noble");
    let _leviathan = reg.interner_mut().intern("Leviathan");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(merfolk);
    subtypes.0.insert(noble);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    let granted_ultimate = ActivatedAbilityDef {
        text: "[-8]: Create an 8/8 blue Leviathan creature token with hexproof.".into(),
        cost: ActivationCost {
            remove_self_counter: Some((CounterKind::Loyalty, 8)),
            ..ActivationCost::default()
        },
        target_requirements: Vec::new(),
        is_mana_ability: false,
        is_loyalty_ability: true,
        activation_zone: ActivationZone::Battlefield,
        is_instant_speed: false,
        face_gate: None,
        effect: create_leviathan_token,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(you_attack),
                intervening_if: Some(if_activated_loyalty_ability_this_turn),
                effect: untap_and_unblockable,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(ObjectFilter::creature().attacking_only()),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            })
            .with_static(vec![ContinuousEffect::filtered_grant_activated(
                NULL_OBJECT_ID,
                ObjectFilter::permanent()
                    .with_types(TypeLine::PLANESWALKER.into())
                    .controlled_by(ControllerConstraint::You),
                granted_ultimate,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}

fn you_attack(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    let GameEvent::AttacksDeclared { attackers } = event else {
        return false;
    };
    if attackers.is_empty() {
        return false;
    }
    let Some(src_ctrl) = state.objects.get(source).map(|o| o.controller) else {
        return false;
    };
    attackers.iter().any(|d| {
        state
            .objects
            .get(d.attacker)
            .is_some_and(|o| o.controller == src_ctrl)
    })
}

fn if_activated_loyalty_ability_this_turn(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    state.loyalty_activated_this_turn.iter().any(|&pw_id| {
        state
            .object_or_lki(pw_id)
            .map_or(state.active_player() == you, |o| o.controller == you)
    })
}

fn untap_and_unblockable(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::Untap { target: *id },
        Effect::CantBeBlocked {
            target: *id,
            duration: Duration::EndOfTurn,
        },
    ]
}

fn create_leviathan_token(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let leviathan = reg
        .interner()
        .lookup("Leviathan")
        .expect("Leviathan interned during register()");
    let mut token_subtypes = SubtypeSet::default();
    token_subtypes.0.insert(leviathan);
    vec![Effect::CreateToken {
        controller: ctx.controller,
        token: TokenDefinition {
            name: leviathan,
            colors: ColorSet::blue(),
            types: TypeLine::CREATURE.into(),
            subtypes: token_subtypes,
            power: Some(PtValue::Fixed(8)),
            toughness: Some(PtValue::Fixed(8)),
            keywords: vec![KeywordAbility::Hexproof],
            abilities: Vec::new(),
        },
    }]
}
