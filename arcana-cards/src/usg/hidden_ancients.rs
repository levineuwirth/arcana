// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hidden Ancients — `{1}{G}` enchantment.
//! "When an opponent casts an enchantment spell, if this permanent is
//! an enchantment, it becomes a 5/5 Treefolk creature."
//!
//! The trigger sets this permanent's card types to creature and its
//! creature types to Treefolk (CR 205.1a). It is no enchantment
//! afterwards, so the "if this permanent is an enchantment" check keeps
//! it from waking twice.

use arcana_core::effects::Effect;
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
    let name = reg.interner_mut().intern("Hidden Ancients");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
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
                            .with_types(TypeLine::ENCHANTMENT.into()),
                    ),
                    caster: ControllerConstraint::Opponent,
                },
                intervening_if: Some(is_an_enchantment),
                effect: become_treefolk,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…it becomes a 5/5 Treefolk creature."
fn become_treefolk(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // Its card types are set to creature and its creature types to
    // Treefolk: it is no enchantment afterwards (CR 205.1a).
    let mut kinds = SubtypeSet::default();
    for name in ["Treefolk"] {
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
            power: 5,
            toughness: 5,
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
