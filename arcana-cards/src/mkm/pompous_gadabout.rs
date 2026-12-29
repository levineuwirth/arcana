// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pompous Gadabout — `{2}{G}` 4/2 Human Citizen.
//! "During your turn, this creature has hexproof."
//! "This creature can't be blocked by creatures that don't have a name."
//! The second line is left out (GAP).

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pompous Gadabout");
    let human = reg.interner_mut().intern("Human");
    let citizen = reg.interner_mut().intern("Citizen");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(citizen);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    // GAP: "can't be blocked by creatures that don't have a name" — filtered
    //      can't-be-blocked static (no name-based block restriction primitive).
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::GrantKeyword(KeywordAbility::Hexproof),
            Duration::WhileControllerTurn,
        ),
    ]))
}
