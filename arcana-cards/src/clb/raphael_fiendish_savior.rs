// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Raphael, Fiendish Savior — `{3}{B}{R}` 4/4 Legendary Devil Noble.
//!
//! * Flying.
//! * Other Demons, Devils, Imps, and Tieflings you control get +1/+1 and
//!   have lifelink.
//! * At the beginning of each end step, if a creature card was put into
//!   your graveyard from anywhere this turn, create a 1/1 red Devil
//!   token with "When this token dies, it deals 1 damage to any target."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, ObjectOrPlayer, TargetChoice, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Raphael, Fiendish Savior");
    let devil = reg.interner_mut().intern("Devil");
    let noble = reg.interner_mut().intern("Noble");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(devil);
    subtypes.0.insert(noble);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{R}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    let demon = reg.interner_mut().intern("Demon");
    let imp = reg.interner_mut().intern("Imp");
    let tiefling = reg.interner_mut().intern("Tiefling");
    // "Other Demons, Devils, Imps, and Tieflings you control get +1/+1 and have lifelink."
    let other_fiends = ObjectFilter::permanent()
        .with_subtypes_any(vec![demon, devil, imp, tiefling])
        .excluding_source()
        .controlled_by(ControllerConstraint::You);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![
                ContinuousEffect::filtered_pump(
                    NULL_OBJECT_ID,
                    other_fiends.clone(),
                    1,
                    1,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::filtered_keyword(
                    NULL_OBJECT_ID,
                    other_fiends,
                    KeywordAbility::Lifelink,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: Some(if_creature_hit_graveyard),
                effect: make_devil_token,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "If a creature card was put into your graveyard from anywhere this turn":
/// what the card is there counts, wherever it has gone since; a token is none.
fn if_creature_hit_graveyard(
    s: &GameState,
    _src: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    script::this_turn_events(s).iter().any(|event| match event {
        GameEvent::ZoneChange {
            to: Zone::Graveyard(p),
            new_id,
            ..
        } if *p == you => s
            .object_or_lki(*new_id)
            .is_some_and(|o| !o.is_token && o.characteristics.types.is_creature()),
        _ => false,
    })
}

fn make_devil_token(_state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let devil = reg.interner().lookup("Devil").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(devil);
    let token = TokenDefinition {
        name: devil,
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfDies,
            intervening_if: None,
            effect: devil_death_ping,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement::any_target()],
        }],
    };
    vec![Effect::CreateToken {
        controller: trig.controller,
        token,
    }]
}

fn devil_death_ping(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let dt = match target {
        TargetChoice::Object(id) => DamageTarget::Object(*id),
        TargetChoice::Player(p) => DamageTarget::Player(*p),
        TargetChoice::ObjectOrPlayer(o) => match o {
            ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
            ObjectOrPlayer::Player(p) => DamageTarget::Player(*p),
        },
    };
    vec![Effect::DealDamage {
        source: trig.source,
        target: dt,
        amount: 1,
    }]
}
