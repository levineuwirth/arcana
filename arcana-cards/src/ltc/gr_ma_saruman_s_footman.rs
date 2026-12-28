// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gríma, Saruman's Footman — `{2}{U}{B}` 1/4 Legendary Creature — Human
//! Advisor (blue/black).
//!
//! * "Gríma can't be blocked." — a printed static.
//! * "Whenever Gríma deals combat damage to a player, that player exiles
//!   cards from the top of their library until they exile an instant or
//!   sorcery card. You may cast that card without paying its mana cost. ..."
//!   — there is no "exile from an opponent's library and let YOU cast it for
//!   free" primitive (RevealUntil moves cards within that player's own zones;
//!   it cannot grant the controller a free cast). GAP'd.

use arcana_core::layers::{Duration, ContinuousEffect, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gríma, Saruman's Footman");
    let human = reg.interner_mut().intern("Human");
    let advisor = reg.interner_mut().intern("Advisor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(advisor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}{B}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![],
        ..Default::default()
    };

    // "Gríma can't be blocked."
    let unblockable = vec![ContinuousEffect::conditional_self(
        NULL_OBJECT_ID,
        SourceCondition::Always,
        SelfModification::CantBeBlocked,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: combat-damage "exile from their library, you may cast for free"
    // has no expressible primitive.
    reg.register(CardDefinition::new(name, chars).with_static(unblockable))
}
