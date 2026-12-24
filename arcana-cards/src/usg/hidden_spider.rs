// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hidden Spider — `{G}` enchantment (Urza's Saga, 1998).
//! "When an opponent casts a creature spell with flying, if this permanent
//! is an enchantment, it becomes a 3/5 Spider creature with reach."
//!
//! The trigger sets this permanent's card types to creature and its
//! creature types to Spider (CR 205.1a). It is no enchantment
//! afterwards, so the "if this permanent is an enchantment" check keeps
//! it from waking twice. GAP: the "with flying" restriction on the
//! spell (no keyword predicate on the filter).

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
    let name = reg.interner_mut().intern("Hidden Spider");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                // GAP: trigger — "a creature spell WITH FLYING"; ObjectFilter
                // has no keyword predicate in this catalog, so the filter is
                // creature-spells-only (over-fires on non-flyers).
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(
                        ObjectFilter::new()
                            .with_types(TypeLine::CREATURE.into()),
                    ),
                    caster: ControllerConstraint::Opponent,
                },
                intervening_if: Some(is_an_enchantment),
                effect: become_spider,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…it becomes a 3/5 Spider creature with reach."
fn become_spider(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // Its card types are set to creature and its creature types to
    // Spider: it is no enchantment afterwards (CR 205.1a).
    let mut kinds = SubtypeSet::default();
    for name in ["Spider"] {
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
            toughness: 5,
            duration: Duration::WhileSourceOnBattlefield,
        },
        Effect::GrantKeyword {
            target: trig.source,
            keyword: KeywordAbility::Reach,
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
