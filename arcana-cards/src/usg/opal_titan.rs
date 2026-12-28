// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Opal Titan — `{2}{W}{W}` enchantment.
//! "When an opponent casts a creature spell, if this permanent is an
//! enchantment, it becomes a 4/4 Giant creature with protection from each
//! of that spell's colors."
//!
//! The trigger sets this permanent's card types to creature and its
//! creature types to Giant (CR 205.1a). It is no enchantment
//! afterwards, so the "if this permanent is an enchantment" check keeps
//! it from waking twice.

use arcana_core::effects::{Effect, KeywordAbility, ProtectionQuality};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Opal Titan");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(
                        ObjectFilter::new()
                            .with_types(TypeLine::CREATURE.into()),
                    ),
                    caster: ControllerConstraint::Opponent,
                },
                intervening_if: Some(is_an_enchantment),
                effect: animate_titan,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…it becomes a 4/4 Giant creature with protection from each of that
/// spell's colors."
fn animate_titan(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "…protection from each of that spell's colors": the spell is on the
    // stack below this trigger, or its last known colors are read.
    let colors = match &trig.trigger_event {
        GameEvent::SpellCast { object_id, .. } => state.compute_characteristics(*object_id)
            .map(|c| c.colors)
            .or_else(|| state.last_known_characteristics(*object_id).map(|c| c.colors)),
        _ => None,
    }.unwrap_or_default();
    // Its card types are set to creature and its creature types to
    // Giant: it is no enchantment afterwards (CR 205.1a).
    let mut kinds = SubtypeSet::default();
    for name in ["Giant"] {
        if let Some(sym) = reg.interner().lookup(name) { kinds.0.insert(sym); }
    }
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_card_types(
                trig.source, trig.source, TypeLine::CREATURE.into(),
                Duration::WhileSourceOnBattlefield),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_creature_types(
                trig.source, trig.source, kinds,
                Duration::WhileSourceOnBattlefield),
        },
        Effect::SetBasePT {
            target: trig.source,
            power: 4,
            toughness: 4,
            duration: Duration::WhileSourceOnBattlefield,
        },
    ]
    .into_iter()
    .chain(colors.iter().map(|color| Effect::GrantKeyword {
        target: trig.source,
        keyword: KeywordAbility::Protection(ProtectionQuality::Color(color)),
        duration: Duration::WhileSourceOnBattlefield,
    }))
    .collect()
}

/// "…if this permanent is an enchantment…"
fn is_an_enchantment(
    s: &GameState,
    src: ObjectId,
    _you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    s.compute_characteristics(src)
        .is_some_and(|c| c.types.0 & TypeLine::ENCHANTMENT != 0)
}
