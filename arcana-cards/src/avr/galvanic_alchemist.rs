// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Galvanic Alchemist — `{2}{U}` 1/4 Creature — Human Wizard.
//!
//! * Soulbond (pair with another unpaired creature when either enters).
//! * As long as this creature is paired with another creature, each of those
//!   creatures has "{2}{U}: Untap this creature."
//!
//! Soulbond has no usable `KeywordAbility` variant and pairing state is not
//! tracked by the engine. The conditional granted untap ability depends on
//! that pairing, so it is also GAP'd. The card is registered with faithful
//! bones.

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Galvanic Alchemist");
    let human = reg.interner_mut().intern("Human");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(4)),
        // GAP: Soulbond — no usable keyword variant; pairing state untracked.
        keywords: vec![],
        ..Default::default()
    };

    // GAP: "As long as this creature is paired with another creature, each of
    // those creatures has '{2}{U}: Untap this creature.'" — a Soulbond
    // pairing-conditional granted activated ability; pairing is not modeled.
    reg.register(CardDefinition::new(name, chars))
}
