// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Craftwork Crusher — `{3}{R}{R}{G}{G}` 7/5 Artifact Creature — Boar Construct.
//! "Trample
//! When this creature enters, choose two —
//! • This creature deals 4 damage to target creature or planeswalker.
//! • Create a 2/2 colorless Wizard Soldier creature token named Cadet.
//! • Draw a card."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Craftwork Crusher");
    let boar = reg.interner_mut().intern("Boar");
    let construct = reg.interner_mut().intern("Construct");
    let _ = reg.interner_mut().intern("Cadet");
    let _ = reg.interner_mut().intern("Wizard");
    let _ = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(boar);
    subtypes.0.insert(construct);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}{R}{G}{G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(7)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };
    let creature_or_pw_target = TargetRequirement {
        filter: TargetFilter::Permanent(
            ObjectFilter::permanent()
                .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER)),
        ),
        count: TargetCount::Exactly(1),
        controller: None,
    };
    // "Choose two" from three distinct modes (A, B, C) has exactly three legal
    // pairs: (A+B), (A+C), and (B+C), each with its exact targeting and
    // printed resolution order (CR 700.2c, CR 608.2b).
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: modal_noop,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Deal 4 damage to target creature or planeswalker, and \
                                      create a 2/2 Cadet token."
                            .into(),
                        target_requirements: vec![creature_or_pw_target.clone()],
                        effect: mode_damage_and_token,
                    },
                    TriggerMode {
                        description: "Deal 4 damage to target creature or planeswalker, and draw \
                                      a card."
                            .into(),
                        target_requirements: vec![creature_or_pw_target],
                        effect: mode_damage_and_draw,
                    },
                    TriggerMode {
                        description: "Create a 2/2 Cadet token, and draw a card.".into(),
                        target_requirements: Vec::new(),
                        effect: mode_token_and_draw,
                    },
                ],
            ),
    )
}

fn modal_noop(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn cadet_token_effect(controller: PlayerId, reg: &CardRegistry) -> Effect {
    let name = reg.interner().lookup("Cadet").unwrap_or_default();
    let mut subtypes = SubtypeSet::new();
    if let Some(wizard) = reg.interner().lookup("Wizard") {
        subtypes.0.insert(wizard);
    }
    if let Some(soldier) = reg.interner().lookup("Soldier") {
        subtypes.0.insert(soldier);
    }
    Effect::CreateToken {
        controller,
        token: TokenDefinition {
            name,
            colors: ColorSet::colorless(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            keywords: Vec::new(),
            abilities: Vec::new(),
        },
    }
}

fn mode_damage_and_token(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::DealDamage {
            source: trig.source,
            target: DamageTarget::Object(*id),
            amount: 4,
        },
        cadet_token_effect(trig.controller, reg),
    ]
}

fn mode_damage_and_draw(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::DealDamage {
            source: trig.source,
            target: DamageTarget::Object(*id),
            amount: 4,
        },
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
    ]
}

fn mode_token_and_draw(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        cadet_token_effect(trig.controller, reg),
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
    ]
}
