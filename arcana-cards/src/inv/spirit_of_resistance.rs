// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Spirit of Resistance — `{2}{W}` enchantment. "As long as you
//! control a permanent of each color, prevent all damage that would
//! be dealt to you."
//!
//! Implementation: the card declares a
//! `ReplacementCondition::WouldDealDamage` replacement on damage to
//! its controller (`TargetFilter::PlayerIs`) with `ReplacementKind::PreventAllDamage`;
//! the "as long as you control a permanent of each color" half lives
//! on a custom `state_gate` built from `conditions::you_control_a`
//! over each of the five colors. Lasts while the enchantment is on
//! the battlefield.

use arcana_core::conditions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Spirit of Resistance");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldDealDamage {
                    source_filter: ObjectFilter::default(),
                    target_filter: TargetFilter::PlayerIs(ControllerConstraint::You),
                    combat: None,
                },
                kind: ReplacementKind::PreventAllDamage,
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: Some(controls_permanent_of_each_color),
            }),
    )
}

/// State gate: do you control at least one permanent of EACH of the
/// five colors?
fn controls_permanent_of_each_color(
    state: &GameState,
    _src: ObjectId,
    you: PlayerId,
) -> bool {
    [
        ColorSet::white(),
        ColorSet::blue(),
        ColorSet::black(),
        ColorSet::red(),
        ColorSet::green(),
    ]
    .into_iter()
    .all(|c| {
        conditions::you_control_a(
            state,
            you,
            &ObjectFilter::permanent().with_colors(c),
        )
    })
}
