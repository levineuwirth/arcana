// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hidden Ancients — `{1}{G}` enchantment.
//! "When an opponent casts an enchantment spell, if this permanent is
//! an enchantment, it becomes a 5/5 Treefolk creature."
//!
//! The opponent-casts-an-enchantment trigger animates this permanent
//! (additive CREATURE type plus 5/5 base P/T). GAPs: the intervening
//! "if this permanent is an enchantment" gate and the Treefolk subtype
//! are not expressible — see the inline comments.

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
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
                // GAP: intervening-if "if this permanent is an enchantment"
                // — no conditions:: predicate checks the source's own type;
                // the trigger fires unconditionally.
                intervening_if: None,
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
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: the Treefolk creature subtype cannot be added (no
    // subtype-changing Effect); the type change and 5/5 base P/T are
    // applied. The change is modeled as lasting while the source remains
    // on the battlefield (the printed change has no duration).
    vec![
        Effect::AddType {
            target: trig.source,
            types: TypeLine::CREATURE.into(),
            duration: Duration::WhileSourceOnBattlefield,
        },
        Effect::SetBasePT {
            target: trig.source,
            power: 5,
            toughness: 5,
            duration: Duration::WhileSourceOnBattlefield,
        },
    ]
}
