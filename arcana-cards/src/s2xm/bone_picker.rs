// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bone Picker — `{3}{B}` 3/2 Bird with Flying and Deathtouch.
//! "This spell costs {3} less to cast if a creature died this turn.
//! Flying, deathtouch"

use arcana_core::conditions;
use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bone Picker");
    let bird = reg.interner_mut().intern("Bird");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Deathtouch],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_cost_reduction(cost_reduction))
}

fn cost_reduction(
    state: &GameState,
    _card: ObjectId,
    _caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    if conditions::a_creature_died_this_turn(state) {
        3
    } else {
        0
    }
}
