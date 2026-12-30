// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Phyrexian Ingester — `{6}{U}` 3/3 Phyrexian Beast.
//! Imprint — When this creature enters, you may exile target nontoken creature.
//! This creature gets +X/+Y, where X is the exiled creature card's power and Y
//! is its toughness.
//!
//! Imprint is not a standalone `KeywordAbility` variant — it is an ability-word
//! marker for the ETB trigger below, so the keyword line is empty.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Phyrexian Ingester");
    let phyrexian = reg.interner_mut().intern("Phyrexian");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(phyrexian);
    subtypes.0.insert(beast);

    let chars = arcana_core::objects::Characteristics {
        name,
        mana_cost: Some(arcana_core::mana::ManaCost::parse("{6}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: imprint_exile,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(ObjectFilter::creature().nontoken()),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
        }),
    )
}

/// GAP: X and Y are read once, off the card as printed: a `*` counts as 0, and
/// the bonus stays if the card leaves exile. That needs an effect that exiles a
/// permanent and remembers it for this one without giving it back later.
fn imprint_exile(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let printed = state
        .objects
        .get(*id)
        .and_then(|o| reg.get(o.card_id))
        .map(|card| &card.base_characteristics);
    let number = |value: Option<&PtValue>| match value {
        Some(PtValue::Fixed(n)) => *n,
        _ => 0,
    };
    let bonus = ContinuousEffect::pump(
        trig.source,
        trig.source,
        number(printed.and_then(|c| c.power.as_ref())),
        number(printed.and_then(|c| c.toughness.as_ref())),
        Duration::WhileSourceOnBattlefield,
    );
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::ExilePermanent { target: *id },
            Effect::InstallContinuousEffect { effect: bonus },
        ])),
        otherwise: None,
    }]
}
