// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Foggy Swamp Hunters — `{3}{B}` 3/4 Human Ranger Ally.
//! "As long as you've drawn two or more cards this turn, this creature has
//! lifelink and menace. (It can't be blocked except by two or more
//! creatures.)"

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Foggy Swamp Hunters");
    let human = reg.interner_mut().intern("Human");
    let ranger = reg.interner_mut().intern("Ranger");
    let ally = reg.interner_mut().intern("Ally");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(ranger);
    subtypes.0.insert(ally);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    let while_two_drawn = |keyword| {
        ContinuousEffect::filtered_keyword(
            NULL_OBJECT_ID,
            ObjectFilter {
                custom: Some(controller_drew_two_this_turn),
                ..ObjectFilter::this_object()
            },
            keyword,
            Duration::WhileSourceOnBattlefield,
        )
    };
    reg.register(CardDefinition::new(name, chars).with_static(vec![
        while_two_drawn(KeywordAbility::Lifelink),
        while_two_drawn(KeywordAbility::Menace),
    ]))
}

fn controller_drew_two_this_turn(hunters: &GameObject, state: &GameState) -> bool {
    script::cards_drawn_this_turn(state, hunters.controller) >= 2
}
