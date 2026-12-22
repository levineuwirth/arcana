// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Consult the Star Charts — `{1}{U}` instant.
//! "Kicker {1}{U}
//! Look at the top X cards of your library, where X is the number of lands you
//! control. Put one of those cards into your hand. If this spell was kicked,
//! put two of those cards into your hand instead. Put the rest on the bottom of
//! your library in a random order."

use arcana_core::effects::{DigDest, DigRest, Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Consult the Star Charts");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        keywords: vec![KeywordAbility::Kicker(
            ManaCost::parse("{1}{U}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Kicker {1}{U}. Look at the top X cards of your library, where X is the number of lands you control. Put one of those cards into your hand. If this spell was kicked, put two of those cards into your hand instead. Put the rest on the bottom of your library in a random order.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let lands_filter = ObjectFilter::permanent()
        .with_types(TypeLine::LAND.into())
        .controlled_by(ControllerConstraint::You);
    let x = script::count_matching(state, &lands_filter, entry.controller);
    if x == 0 {
        return Vec::new();
    }
    let take = if entry.kicked { 2 } else { 1 };
    vec![Effect::DigTopNTo {
        player: entry.controller,
        count: x,
        filter: None,
        min: take,
        max: take,
        dest: DigDest::Hand,
        rest: DigRest::BottomRandom,
    }]
}
