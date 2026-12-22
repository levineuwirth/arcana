// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Exdeath, Void Warlock // Neo Exdeath, Dimension's End
//!
//! Front face: Legendary Creature — Spirit Warlock, {1}{B}{G}, 3/3.
//! When Exdeath enters, you gain 3 life.
//! At the beginning of your end step, if there are six or more permanent cards in
//! your graveyard, transform Exdeath.
//!
//! Back face: Legendary Creature — Spirit Avatar, Trample.
//! Neo Exdeath's power is equal to the number of permanent cards in your graveyard.
//! (A printed static, live while the back face shows.)
//! GAP: Back-face-only triggered ability not modeled.
//! The "if there are six or more permanent cards in your graveyard, transform" clause is a
//! pure intervening-if on the end-step trigger, modeled via
//! `conditions::graveyard_matching_at_least` over the permanent card types.

use arcana_core::conditions;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration, StaticAbilityDef, push_static_ability};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    ControllerConstraint, PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Exdeath, Void Warlock");
    let spirit_sub = reg.interner_mut().intern("Spirit");
    let warlock_sub = reg.interner_mut().intern("Warlock");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit_sub);
    subtypes.0.insert(warlock_sub);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    let back_name = reg.interner_mut().intern("Neo Exdeath, Dimension's End");
    let avatar_sub = reg.interner_mut().intern("Avatar");
    let spirit_sub2 = reg.interner_mut().intern("Spirit");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(spirit_sub2);
    back_subtypes.0.insert(avatar_sub);

    // The back face's printed `*`: the number of permanent cards in your
    // graveyard. The permanent turns over in place, so the front's definition
    // carries the static (dim until face 1 shows); the back's characteristics
    // carry it too, for a permanent that enters with this face up.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceShowsFace(1),
    )];
    let mut back_chars = Characteristics {
        name: back_name,
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes: back_subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        keywords: vec![KeywordAbility::Trample],
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    push_static_ability(&mut back_chars, StaticAbilityDef::new(star.clone()));
    let back = CardFace {
        name: back_name,
        characteristics: back_chars,
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            .with_static(star)
            // ETB: you gain 3 life.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_gain_life,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            // Beginning of end step: if 6+ permanent cards in graveyard, transform.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(iif_six_permanents_in_gy),
                effect: end_step_transform,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// Power: the number of permanent cards in its controller's graveyard.
/// Toughness 3.
fn star_value(s: &GameState, source: ObjectId) -> (i32, i32) {
    let you = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = s.objects.objects_in_zone(Zone::Graveyard(you))
        .filter(|o| !o.is_token && o.characteristics.types.is_permanent())
        .count() as i32;
    (n, 3)
}

fn iif_six_permanents_in_gy(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    conditions::graveyard_matching_at_least(
        state,
        you,
        &ObjectFilter::new().with_types_any(TypeLine(
            TypeLine::ARTIFACT
                | TypeLine::CREATURE
                | TypeLine::ENCHANTMENT
                | TypeLine::LAND
                | TypeLine::PLANESWALKER
                | TypeLine::BATTLE,
        )),
        6,
    )
}

fn etb_gain_life(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife {
        player: trig.controller,
        amount: 3,
    }]
}

fn end_step_transform(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Transform { target: trig.source }]
}
