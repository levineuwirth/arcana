// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Quick-Draw Katana — `{2}` artifact — Equipment.
//! "During your turn, equipped creature gets +2/+0 and has first strike.
//! Equip {2}"

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Quick-Draw Katana");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![
                ContinuousEffect::attached_pt(NULL_OBJECT_ID, 2, 0, Duration::WhileControllerTurn),
                ContinuousEffect::attached_keyword(NULL_OBJECT_ID, KeywordAbility::FirstStrike, Duration::WhileControllerTurn),
            ])
            .with_equip(ManaCost::parse("{2}").expect("valid cost")),
    )
}
