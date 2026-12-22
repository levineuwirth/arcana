// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Plasma Cascade — `{2}{R}` instant.
//!
//! Plasma Cascade deals 3 damage to any target. You may discard a card. If you
//! do, draw a card.

use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Plasma Cascade");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Plasma Cascade deals 3 damage to any target. You may discard a card. If you \
                   do, draw a card."
                .into(),
            target_requirements: vec![TargetRequirement::any_target()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let dt = match target {
        TargetChoice::Object(id) => DamageTarget::Object(*id),
        TargetChoice::Player(p) => DamageTarget::Player(*p),
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => DamageTarget::Object(*id),
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => DamageTarget::Player(*p),
    };
    let mut effects = vec![Effect::DealDamage {
        source: entry.source,
        target: dt,
        amount: 3,
    }];
    if script::hand_size(state, entry.controller) > 0 {
        effects.push(Effect::May {
            player: entry.controller,
            then: Box::new(Effect::Sequence(vec![
                Effect::Discard {
                    player: entry.controller,
                    count: 1,
                    choice: DiscardChoice::ControllerChooses,
                },
                Effect::DrawCards {
                    player: entry.controller,
                    count: 1,
                },
            ])),
            otherwise: None,
        });
    }
    effects
}
