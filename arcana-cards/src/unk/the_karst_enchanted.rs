// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Karst, Enchanted — `{2}{U}{G}` 4/4 Legendary blue/green Enchantment Creature
//! — Elemental. "{3}{U}, {T}, Sacrifice another creature: Search your library for up
//! to four cards that don't share a mana value, power, toughness, or card type with
//! each other. Target opponent chooses two of those cards. Put the chosen cards into
//! your graveyard and the rest into your hand. Then shuffle."
//! GAP: the ability is left out, so that nobody pays for nothing. No effect
//! searches for cards that differ from each other and has an opponent choose.

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Karst, Enchanted");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}{G}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::green(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE).into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars))
}
