// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hand of Honor — `{W}{W}` 2/2 Creature — Human Samurai.
//! "Protection from black"
//! "Bushido 1" (Whenever this creature blocks or becomes blocked, it gets
//! +1/+1 until end of turn.)
//!
//! Decomposition:
//! - Keyword line: Bushido 1 → `KeywordAbility::Bushido(1)`, and protection
//!   from black.

use arcana_core::effects::{KeywordAbility, ProtectionQuality};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, Color, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hand of Honor");
    let human = reg.interner_mut().intern("Human");
    let samurai = reg.interner_mut().intern("Samurai");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(samurai);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![
            KeywordAbility::Bushido(1),
            KeywordAbility::Protection(ProtectionQuality::Color(Color::Black)),
        ],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars))
}
