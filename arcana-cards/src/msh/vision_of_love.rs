// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vision of Love — `{1}{R}` instant.
//! "You may sacrifice an artifact or discard a card. If you do, draw two
//! cards."

use arcana_core::actions::{OptionalPaymentKind, SacrificeFilter};
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vision of Love");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "You may sacrifice an artifact or discard a card. If you do, draw two cards.".into(),
            target_requirements: vec![],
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
    vec![Effect::OptionalPayment {
        chooser: entry.controller,
        cost: OptionalPaymentKind::Sacrifice(SacrificeFilter::Artifact),
        then: Box::new(Effect::DrawCards {
            player: entry.controller,
            count: 2,
        }),
        else_effect: Some(Box::new(Effect::OptionalPayment {
            chooser: entry.controller,
            cost: OptionalPaymentKind::Discard(1),
            then: Box::new(Effect::DrawCards {
                player: entry.controller,
                count: 2,
            }),
            else_effect: None,
        })),
    }]
}
