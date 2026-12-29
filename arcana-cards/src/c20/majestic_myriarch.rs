// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Majestic Myriarch — `{4}{G}` Creature — Chimera */*.
//!
//! Majestic Myriarch's power and toughness are each equal to twice the number
//! of creatures you control.
//! At the beginning of each combat, this creature gains flying until end of
//! turn if you control a creature with flying. The same is true for first
//! strike, double strike, deathtouch, haste, hexproof, indestructible,
//! lifelink, menace, reach, trample, and vigilance.

use arcana_core::conditions;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Majestic Myriarch");
    let chimera = reg.interner_mut().intern("Chimera");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(chimera);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // `*/*` — both axes are a CDA: twice the number of creatures you
        // control. Resolved at Layer 7a by the printed static.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        keywords: vec![],
        ..Default::default()
    };

    // Layer 7a self-CDA: P/T each equal to twice the number of creatures you
    // control.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::PhaseBegins {
                phase: Phase::Combat,
                whose: ControllerConstraint::Any,
            },
            intervening_if: None,
            effect: share_keywords,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// P/T = twice the number of creatures you control.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == who && o.characteristics.types.is_creature())
        .count() as i32;
    (2 * n, 2 * n)
}

/// "…this creature gains flying until end of turn if you control a creature
/// with flying. The same is true for" the rest of the list.
fn share_keywords(state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    [
        KeywordAbility::Flying,
        KeywordAbility::FirstStrike,
        KeywordAbility::DoubleStrike,
        KeywordAbility::Deathtouch,
        KeywordAbility::Haste,
        KeywordAbility::Hexproof,
        KeywordAbility::Indestructible,
        KeywordAbility::Lifelink,
        KeywordAbility::Menace,
        KeywordAbility::Reach,
        KeywordAbility::Trample,
        KeywordAbility::Vigilance,
    ]
    .into_iter()
    .filter(|k| conditions::you_control_a(state, trig.controller, &ObjectFilter::creature().with_keyword(k.clone())))
    .map(|keyword| Effect::GrantKeyword { target: trig.source, keyword, duration: Duration::EndOfTurn })
    .collect()
}
