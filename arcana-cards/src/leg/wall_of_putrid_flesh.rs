// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Wall of Putrid Flesh — `{2}{B}` 2/4 Wall with Defender.
//! "Protection from white" — a keyword.
//! "Prevent all damage that would be dealt to this creature by
//! enchanted creatures."

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Wall of Putrid Flesh");
    let wall = reg.interner_mut().intern("Wall");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wall);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![
            KeywordAbility::Defender,
            KeywordAbility::Protection(ProtectionQuality::Color(Color::White)),
        ],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_replacement(ReplacementEffect {
        source: NULL_OBJECT_ID,
        id: 0,
        condition: ReplacementCondition::WouldDealDamage {
            source_filter: ObjectFilter::creature().enchanted(),
            target_filter: TargetFilter::Permanent(ObjectFilter::this_object()),
            combat: None,
        },
        kind: ReplacementKind::PreventAllDamage,
        is_self_replacement: false,
        duration: ReplacementDuration::WhileSourceOnBattlefield,
        state_gate: None,
    }))
}
