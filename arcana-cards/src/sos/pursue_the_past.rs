// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pursue the Past — `{R}{W}` Sorcery.
//! "You gain 2 life. You may discard a card. If you do, draw two cards.
//! Flashback {2}{R}{W} (You may cast this card from your graveyard for its flashback cost. Then exile it.)"

use arcana_core::actions::OptionalPaymentKind;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pursue the Past");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{2}{R}{W}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "You gain 2 life. You may discard a card. If you do, draw two cards.".into(),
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
    vec![
        Effect::GainLife {
            player: entry.controller,
            amount: 2,
        },
        Effect::OptionalPayment {
            chooser: entry.controller,
            cost: OptionalPaymentKind::Discard(1),
            then: Box::new(Effect::DrawCards {
                player: entry.controller,
                count: 2,
            }),
            else_effect: None,
        },
    ]
}
