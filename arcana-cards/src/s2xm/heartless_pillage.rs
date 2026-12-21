// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Heartless Pillage — `{2}{B}` sorcery.
//! "Target opponent discards two cards.
//! Raid — If you attacked this turn, create a Treasure token."

use arcana_core::effects::{CommodityToken, DiscardChoice, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Heartless Pillage");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(
        SpellAbilityDef {
            text: "Target opponent discards two cards. Raid — If you attacked this turn, create a Treasure token.".into(),
            target_requirements: vec![TargetRequirement::target_opponent()],
            modal: None,
            effect: resolve,
        },
    ))
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(opp)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let mut effects = vec![Effect::Discard {
        player: *opp,
        count: 2,
        choice: DiscardChoice::ControllerChooses,
    }];
    if script::player_attacked_this_turn(state, entry.controller) {
        effects.push(Effect::CreateCommodityToken {
            controller: entry.controller,
            kind: CommodityToken::Treasure,
            count: 1,
        });
    }
    effects
}
