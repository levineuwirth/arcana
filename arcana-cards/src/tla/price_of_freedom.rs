// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Price of Freedom — `{1}{R}` sorcery — Lesson.
//! "Destroy target artifact or land an opponent controls. Its controller may
//! search their library for a basic land card, put it onto the battlefield
//! tapped, then shuffle.
//! Draw a card."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Price of Freedom");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        subtypes: SubtypeSet::from_names(reg.interner_mut(), ["Lesson"]),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Destroy target artifact or land an opponent controls. Its controller may search their library for a basic land card, put it onto the battlefield tapped, then shuffle.\nDraw a card.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::permanent()
                        .with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::LAND))
                        .controlled_by(ControllerConstraint::Opponent),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    // Read before the permanent leaves. The search does not depend on the
    // permanent having been destroyed.
    let its_controller = script::target_controller(state, *id, entry.controller);
    vec![
        Effect::DestroyPermanent { target: *id },
        Effect::May {
            player: its_controller,
            then: Box::new(Effect::TutorToBattlefield {
                player: its_controller,
                filter: ObjectFilter::new()
                    .with_types(TypeLine::LAND.into())
                    .with_supertypes(SupertypeSet::new().with(SupertypeSet::BASIC)),
                tapped: true,
            }),
            otherwise: None,
        },
        Effect::DrawCards {
            player: entry.controller,
            count: 1,
        },
    ]
}
