// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Elvish Champion — `{1}{G}{G}` 2/2 Elf. "Other Elf creatures get +1/+1 and
//! have forestwalk."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Elvish Champion");
    let elf = reg.interner_mut().intern("Elf");
    let forest = reg.interner_mut().intern("Forest");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    let other_elves = ObjectFilter::creature()
        .with_subtype_sym(elf)
        .excluding_source();
    reg.register(
        CardDefinition::new(name, chars).with_static(vec![
            ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_elves.clone(),
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            ),
            ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                other_elves,
                KeywordAbility::Landwalk(forest),
                Duration::WhileSourceOnBattlefield,
            ),
        ]),
    )
}
