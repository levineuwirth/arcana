// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Lilah, Undefeated Slickshot — `{1}{U}{R}` 3/3 Legendary Creature — Human
//! Rogue (red/blue).
//!
//! Oracle text:
//! * Prowess (Whenever you cast a noncreature spell, this creature gets +1/+1
//!   until end of turn.) — `KeywordAbility::Prowess`; the engine puts the
//!   trigger on the stack (CR 702.108a).
//! * Whenever you cast a multicolored instant or sorcery spell from your hand,
//!   exile that spell instead of putting it into your graveyard as it resolves;
//!   if you do, it becomes plotted. — GAP: this is a resolution-time
//!   replacement plus the Plot mechanic; there is no Effect variant for
//!   "exile-instead-of-graveyard-and-make-plotted", and the `Plot` keyword is
//!   not in the usable surface.

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Lilah, Undefeated Slickshot");
    let human = reg.interner_mut().intern("Human");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{R}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Prowess],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars),
        // GAP: "Whenever you cast a multicolored instant or sorcery spell from
        // your hand, exile that spell instead of putting it into your graveyard
        // as it resolves. If you do, it becomes plotted." — no Effect variant
        // for the exile-instead-of-graveyard replacement combined with the Plot
        // mechanic; Plot is also not in the usable keyword surface.
    )
}

