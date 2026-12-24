// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Opal Champion — `{2}{W}` enchantment.
//! "When an opponent casts a creature spell, if this permanent is an
//! enchantment, it becomes a 3/3 Knight creature with first strike."
//!
//! The trigger sets this permanent's card types to creature and its
//! creature types to Knight (CR 205.1a). It is no enchantment
//! afterwards, so the "if this permanent is an enchantment" check keeps
//! it from waking twice.

use arcana_core::effects::{Effect, KeywordAbility};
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
    let name = reg.interner_mut().intern("Opal Champion");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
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
                        ObjectFilter::new().with_types(TypeLine::CREATURE.into()),
                    ),
                    caster: ControllerConstraint::Opponent,
                },
                intervening_if: Some(is_an_enchantment),
                effect: awaken_champion,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…it becomes a 3/3 Knight creature with first strike."
fn awaken_champion(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // Its card types are set to creature and its creature types to
    // Knight: it is no enchantment afterwards (CR 205.1a).
    let mut kinds = SubtypeSet::default();
    for name in ["Knight"] {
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
            power: 3,
            toughness: 3,
            duration: Duration::WhileSourceOnBattlefield,
        },
        Effect::GrantKeyword {
            target: trig.source,
            keyword: KeywordAbility::FirstStrike,
            duration: Duration::WhileSourceOnBattlefield,
        },
    ]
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
