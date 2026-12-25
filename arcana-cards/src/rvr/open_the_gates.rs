// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Open the Gates — `{G}` sorcery. "Search your library for a basic
//! land card or Gate card, reveal it, put it into your hand, then
//! shuffle."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{listed_subtype, CardId, ColorSet, SmallString, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Open the Gates");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for a basic land card or Gate card, reveal it, put it into your hand, then shuffle.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

const GATE: SmallString = listed_subtype("Gate");

fn is_basic_land_or_gate(obj: &GameObject, _state: &GameState) -> bool {
    let chars = &obj.characteristics;
    (chars.types.is_land() && chars.supertypes.is_basic()) || chars.subtypes.contains(GATE)
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::TutorToHand {
        player: entry.controller,
        filter: ObjectFilter {
            custom: Some(is_basic_land_or_gate),
            ..ObjectFilter::default()
        },
        reveal: true,
    }]
}
