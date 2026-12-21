// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Captain Mar-Vell, Space-Born — `{4}{W}` 4/4 Legendary Kree Soldier Hero.
//! "Flying, vigilance
//! Cosmic Awareness — As long as an opponent has cast a spell this turn, you
//! may cast spells as though they had flash."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Captain Mar-Vell, Space-Born");
    let kree = reg.interner_mut().intern("Kree");
    let soldier = reg.interner_mut().intern("Soldier");
    let hero = reg.interner_mut().intern("Hero");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(kree);
    subtypes.0.insert(soldier);
    subtypes.0.insert(hero);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Vigilance],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_static(vec![
            ContinuousEffect::cast_as_though_flash(
                NULL_OBJECT_ID,
                ObjectFilter {
                    custom: Some(opponent_cast_spell_this_turn),
                    ..ObjectFilter::default()
                },
                Duration::WhileSourceOnBattlefield,
            ),
        ]),
    )
}

fn opponent_cast_spell_this_turn(spell: &GameObject, state: &GameState) -> bool {
    script::opponents(state, spell.controller)
        .into_iter()
        .any(|opp| script::spells_cast_this_turn(state, &ObjectFilter::default(), opp) >= 1)
}
