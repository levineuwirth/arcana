// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sokka, Bold Boomeranger — `{U}{R}` 1/1 Legendary Human Warrior Ally.
//! "When Sokka enters, discard up to two cards, then draw that many cards.
//! Whenever you cast an artifact or Lesson spell, put a +1/+1 counter on
//! Sokka."
//!
//! "Up to two" is asked as "discard two?", then "discard one?", so the number
//! drawn is known in each branch. Only what the hand can cover is asked.

use std::sync::OnceLock;

use arcana_core::actions::OptionalPaymentKind;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SmallString, StringInterner, SubtypeSet,
    SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sokka, Bold Boomeranger");
    let human = reg.interner_mut().intern("Human");
    let warrior = reg.interner_mut().intern("Warrior");
    let ally = reg.interner_mut().intern("Ally");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(warrior);
    subtypes.0.insert(ally);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}{R}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: discard_then_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(ObjectFilter {
                        custom: Some(is_artifact_or_lesson),
                        ..ObjectFilter::new()
                    }),
                    caster: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: put_counter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn discard_then_draw(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let you = trig.controller;
    let most = script::hand_size(state, you).min(2);
    (1..=most)
        .fold(None, |fewer, n| {
            Some(Effect::OptionalPayment {
                chooser: you,
                cost: OptionalPaymentKind::Discard(n),
                then: Box::new(Effect::DrawCards { player: you, count: n }),
                else_effect: fewer.map(Box::new),
            })
        })
        .into_iter()
        .collect()
}

/// The handle of "Lesson". Every interner gives the rules' subtypes the same
/// handles (`arcana_core::types::SPELL_TYPES`), so a filter function, which has
/// no registry, can name one.
fn lesson() -> SmallString {
    static LESSON: OnceLock<SmallString> = OnceLock::new();
    *LESSON.get_or_init(|| {
        StringInterner::new().lookup("Lesson").expect("Lesson is a listed spell type")
    })
}

/// Reads the subtypes themselves: a changeling spell is every creature type,
/// and a subtype filter would take it for a Lesson.
fn is_artifact_or_lesson(spell: &GameObject, state: &GameState) -> bool {
    let matches = |c: &Characteristics| {
        c.types.0 & TypeLine::ARTIFACT != 0 || c.subtypes.contains(lesson())
    };
    match state.characteristics_view(spell.id) {
        Some(now) => matches(&now),
        None => matches(&spell.characteristics),
    }
}

fn put_counter(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: trig.source,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
