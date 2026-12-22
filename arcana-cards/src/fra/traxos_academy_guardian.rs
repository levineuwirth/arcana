// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Traxos, Academy Guardian — `{3}{U}` 1/5 Legendary Artifact Creature — Dragon
//! Construct with Flying, Vigilance, and Prowess.
//! "This spell costs {2} less to cast if you've cast a noncreature spell this
//! turn.
//! Flying, vigilance
//! Prowess"

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Traxos, Academy Guardian");
    let dragon = reg.interner_mut().intern("Dragon");
    let construct = reg.interner_mut().intern("Construct");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dragon);
    subtypes.0.insert(construct);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![
            KeywordAbility::Flying,
            KeywordAbility::Vigilance,
            KeywordAbility::Prowess,
        ],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_spell_cost_reduction(noncreature_cast_reduction),
    )
}

fn noncreature_cast_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    let noncreature = ObjectFilter::new().without_types(TypeLine::CREATURE.into());
    if script::spells_cast_this_turn(state, &noncreature, caster) >= 1 {
        2
    } else {
        0
    }
}
