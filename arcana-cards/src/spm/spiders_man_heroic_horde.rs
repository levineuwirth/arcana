// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Spiders-Man, Heroic Horde — `{1}{G}` Legendary Creature — Spider Hero 2/3.
//!
//! Web-slinging {4}{G}{G}
//! When Spiders-Man enters, if they were cast using web-slinging, you gain 3
//! life and create two 2/1 green Spider creature tokens with reach.
//!
//! GAP: "Web-slinging {4}{G}{G}", and with it "if they were cast using web-slinging,
//! you gain 3 life and create two 2/1 green Spider creature tokens with reach". No
//! `CastModifier` pays a web-slinging cost, so this is always cast for its mana
//! cost and the ability never triggers.

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Spiders-Man, Heroic Horde");
    let spider = reg.interner_mut().intern("Spider");
    let hero = reg.interner_mut().intern("Hero");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spider);
    subtypes.0.insert(hero);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars))
}
