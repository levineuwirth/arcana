// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dark Petition — `{3}{B}{B}` sorcery. "Search your library for a card,
//! put that card into your hand, then shuffle. Spell mastery — If there are
//! two or more instant and/or sorcery cards in your graveyard, add
//! {B}{B}{B}."

use arcana_core::effects::Effect;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, ManaColor, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dark Petition");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for a card, put that card into your hand, then shuffle. \
                   Spell mastery — If there are two or more instant and/or sorcery cards in your \
                   graveyard, add {B}{B}{B}."
                .into(),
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
    let mut effects = vec![Effect::TutorToHand {
        player: entry.controller,
        filter: ObjectFilter::default(),
        reveal: false,
    }];
    let inst_sorc = ObjectFilter::new()
        .with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY));
    if script::graveyard_matching(state, &inst_sorc, entry.controller, entry.controller) >= 2 {
        effects.push(Effect::AddMana {
            player: entry.controller,
            mana: vec![ManaUnit::plain(ManaColor::Black, entry.source); 3],
        });
    }
    effects
}
