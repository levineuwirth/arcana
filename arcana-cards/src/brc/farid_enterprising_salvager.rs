// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Farid, Enterprising Salvager — `{2}{R}` 3/3 Legendary Human Soldier.
//! "Whenever a nontoken artifact you control is put into a graveyard from the
//! battlefield, create a colorless artifact token named Scrap."
//! "{1}{R}, Sacrifice an artifact: Choose one —
//! • Put a +1/+1 counter on Farid. It gains menace until end of turn.
//! • Goad target creature.
//! • Discard a card, then draw a card."
//! Each mode is an ability of its own: the mode is chosen as the ability is
//! activated (CR 700.2a), so choosing the ability is choosing the mode.

use arcana_core::effects::{DiscardChoice, Effect, KeywordAbility, TokenDefinition};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Farid, Enterprising Salvager");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    // Pre-intern the token name so the resolver can recover it.
    let _scrap = reg.interner_mut().intern("Scrap");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    let nontoken_artifact = ObjectFilter::new()
        .with_types(TypeLine::ARTIFACT.into())
        .controlled_by(ControllerConstraint::You)
        .nontoken();

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: nontoken_artifact,
                    from: Some(Zone::Battlefield),
                    to: Zone::Graveyard(0),
                },
                intervening_if: None,
                effect: make_scrap,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(sacrifice_ability(
                "{1}{R}, Sacrifice an artifact: Put a +1/+1 counter on Farid. It gains menace until end of turn.",
                Vec::new(), counter_and_menace))
            .with_activated_ability(sacrifice_ability(
                "{1}{R}, Sacrifice an artifact: Goad target creature.",
                vec![TargetRequirement::target_creature()], goad_target))
            .with_activated_ability(sacrifice_ability(
                "{1}{R}, Sacrifice an artifact: Discard a card, then draw a card.",
                Vec::new(), discard_then_draw)),
    )
}

fn make_scrap(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let scrap = reg.interner().lookup("Scrap").unwrap_or_default();
    let token = TokenDefinition {
        name: scrap,
        colors: ColorSet::colorless(),
        types: TypeLine::ARTIFACT.into(),
        subtypes: SubtypeSet::default(),
        power: None,
        toughness: None,
        keywords: vec![],
        abilities: vec![],
    };
    vec![Effect::CreateToken { controller: trig.controller, token }]
}

fn sacrifice_ability(
    text: &str,
    target_requirements: Vec<TargetRequirement>,
    effect: fn(&GameState, &ActivationContext, &CardRegistry) -> Vec<Effect>,
) -> ActivatedAbilityDef {
    ActivatedAbilityDef {
        text: text.into(),
        cost: ActivationCost {
            mana_cost: ManaCost::parse("{1}{R}").expect("valid cost"),
            sacrifice_other: Some(ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into())),
            ..ActivationCost::default()
        },
        target_requirements,
        is_mana_ability: false,
        is_loyalty_ability: false,
        activation_zone: ActivationZone::Battlefield,
        is_instant_speed: true,
        face_gate: None,
        effect,
    }
}

fn counter_and_menace(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::AddCounters { target: ctx.source, kind: CounterKind::PlusOnePlusOne, count: 1 },
        Effect::GrantKeyword { target: ctx.source, keyword: KeywordAbility::Menace, duration: Duration::EndOfTurn },
    ]
}

fn goad_target(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else { return Vec::new() };
    vec![Effect::Goad { target: *id, goader: ctx.controller, duration: Duration::UntilYourNextTurn(ctx.controller) }]
}

fn discard_then_draw(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![
        Effect::Discard { player: ctx.controller, count: 1, choice: DiscardChoice::ControllerChooses },
        Effect::DrawCards { player: ctx.controller, count: 1 },
    ]
}
