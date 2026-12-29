// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Splash Portal — `{U}` sorcery. "Exile target creature you control,
//! then return it to the battlefield under its owner's control. If
//! that creature is a Bird, Frog, Otter, or Rat, draw a card."

use arcana_core::effects::{Condition, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Splash Portal");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Exile target creature you control, then return it to the battlefield under its owner's control. If that creature is a Bird, Frog, Otter, or Rat, draw a card.".into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature()
                            .controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else { return Vec::new(); };
    // The return finds the card this resolution exiled (CR 400.7j).
    // "If that creature is a Bird, Frog, Otter, or Rat" asks the permanent
    // the card is once it is back: the condition finds it by the same id.
    let kinds: Vec<_> = ["Bird", "Frog", "Otter", "Rat"].into_iter()
        .filter_map(|word| reg.interner().lookup(word))
        .collect();
    vec![
        Effect::ExilePermanent { target: *id },
        Effect::ReturnFromExileToBattlefield { target: *id },
        Effect::Conditional {
            condition: Condition::ObjectMatches {
                object: *id,
                filter: ObjectFilter::creature().with_subtypes_any(kinds),
                you: entry.controller,
            },
            then: Box::new(Effect::DrawCards { player: entry.controller, count: 1 }),
            otherwise: None,
        },
    ]
}
