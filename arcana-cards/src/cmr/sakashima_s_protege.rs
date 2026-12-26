// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sakashima's Protege — `{4}{U}{U}` 3/1 Creature — Shapeshifter.
//! Flash.
//! Cascade (the keyword and its cast trigger, `keywords::cascade_trigger_def`).
//! You may have this creature enter as a copy of any permanent that
//! entered this turn (GAP — enter-as-copy replacement is a static, not a
//! triggered/activated ability).

use arcana_core::effects::KeywordAbility;
use arcana_core::keywords::cascade_trigger_def;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sakashima's Protege");
    let shapeshifter = reg.interner_mut().intern("Shapeshifter");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shapeshifter);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Flash, KeywordAbility::Cascade],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(cascade_trigger_def(1)),
    )
}
