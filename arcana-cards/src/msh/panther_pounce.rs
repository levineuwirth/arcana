// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Panther Pounce — `{W}` instant.
//! "Target player investigates. Target creature gets +1/+0 and gains flying until
//! end of turn. Untap it."

use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Panther Pounce");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target player investigates. Target creature gets +1/+0 and gains flying until end of turn. Untap it.".into(),
            target_requirements: vec![
                TargetRequirement::target_player(),
                TargetRequirement::target_creature(),
            ],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(TargetChoice::Player(player)) = entry.targets.targets.first() {
        effects.push(Effect::CreateCommodityToken {
            controller: *player,
            kind: CommodityToken::Clue,
            count: 1,
        });
    }
    if let Some(TargetChoice::Object(creature)) = entry.targets.targets.get(1) {
        effects.push(Effect::Pump {
            target: *creature,
            power: 1,
            toughness: 0,
            duration: Duration::EndOfTurn,
            keywords: vec![KeywordAbility::Flying],
        });
        effects.push(Effect::Untap { target: *creature });
    }
    effects
}
