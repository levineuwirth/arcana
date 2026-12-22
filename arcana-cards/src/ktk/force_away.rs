// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Force Away — `{1}{U}` Instant.
//! "Return target creature to its owner's hand.
//! Ferocious — If you control a creature with power 4 or greater, you may draw a card. If you do, discard a card."

use arcana_core::effects::{Condition, DiscardChoice, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Force Away");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Return target creature to its owner's hand. Ferocious — If you control a creature with power 4 or greater, you may draw a card. If you do, discard a card.".into(),
            target_requirements: vec![TargetRequirement::target_creature()],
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
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let ferocious_filter = ObjectFilter::creature()
        .with_min_power(4)
        .controlled_by(ControllerConstraint::Player(entry.controller));
    vec![
        Effect::ReturnToHand { target: *id },
        Effect::Conditional {
            condition: Condition::ControlPermanentMatching(ferocious_filter),
            then: Box::new(Effect::May {
                player: entry.controller,
                then: Box::new(Effect::Sequence(vec![
                    Effect::DrawCards {
                        player: entry.controller,
                        count: 1,
                    },
                    Effect::Discard {
                        player: entry.controller,
                        count: 1,
                        choice: DiscardChoice::ControllerChooses,
                    },
                ])),
                otherwise: None,
            }),
            otherwise: None,
        },
    ]
}
