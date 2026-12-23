// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! From Father to Son — `{1}{W}` Sorcery.
//! "Search your library for a Vehicle card, reveal it, and put it into your
//! hand. If this spell was cast from a graveyard, put that card onto the
//! battlefield instead. Then shuffle.
//! Flashback {4}{W}{W}{W}."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("From Father to Son");
    let _vehicle = reg.interner_mut().intern("Vehicle");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{4}{W}{W}{W}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "Search your library for a Vehicle card, reveal it, and put it into your hand. \
               If this spell was cast from a graveyard, put that card onto the battlefield \
               instead. Then shuffle."
            .into(),
        target_requirements: Vec::new(),
        modal: None,
        effect: resolve,
    }))
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(vehicle) = reg.interner().lookup("Vehicle") else {
        return vec![Effect::Shuffle {
            player: entry.controller,
        }];
    };
    let filter = ObjectFilter::new()
        .with_types(TypeLine::ARTIFACT.into())
        .with_subtype_sym(vehicle);
    let is_copy = state.objects.get(entry.id).is_some_and(|o| o.is_spell_copy);
    if matches!(entry.cast_from_zone, Zone::Graveyard(_)) && !is_copy {
        vec![Effect::TutorToBattlefield {
            player: entry.controller,
            filter,
            tapped: false,
        }]
    } else {
        vec![Effect::TutorToHand {
            player: entry.controller,
            filter,
            reveal: true,
        }]
    }
}
