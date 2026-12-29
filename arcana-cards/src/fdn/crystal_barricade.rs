// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Crystal Barricade — `{1}{W}` 0/4 Artifact Creature — Wall with Defender.
//! "You have hexproof."
//! "Prevent all noncombat damage that would be dealt to other creatures you
//! control."
//!
//! Defender is a base keyword. "You have hexproof" is left out (GAP).

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Crystal Barricade");
    let wall = reg.interner_mut().intern("Wall");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wall);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Defender],
        ..Default::default()
    };

    // GAP: static "You have hexproof" (player-level static keyword grant).
    reg.register(CardDefinition::new(name, chars).with_replacement(ReplacementEffect {
        source: NULL_OBJECT_ID,
        id: 0,
        condition: ReplacementCondition::WouldDealDamage {
            source_filter: ObjectFilter::default(),
            target_filter: TargetFilter::Permanent(
                ObjectFilter::creature()
                    .controlled_by(ControllerConstraint::You)
                    .excluding_source(),
            ),
            combat: Some(false),
        },
        kind: ReplacementKind::PreventAllDamage,
        is_self_replacement: false,
        duration: ReplacementDuration::WhileSourceOnBattlefield,
        state_gate: None,
    }))
}
