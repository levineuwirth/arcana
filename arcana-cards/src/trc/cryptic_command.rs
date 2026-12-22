// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cryptic Command — `{1}{U}{U}{U}` instant, "Choose two — Counter target
//! spell; return target permanent to its owner's hand; tap all creatures your
//! opponents control; or draw a card."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cryptic Command");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose two —\n• Counter target spell.\n• Return target permanent to its owner's hand.\n• Tap all creatures your opponents control.\n• Draw a card.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 2,
            max_modes: 2,
            clauses: vec![
                ModeClause {
                    text: "Counter target spell.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Spell(ObjectFilter::default()),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Return target permanent to its owner's hand.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(ObjectFilter::permanent()),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Tap all creatures your opponents control.".into(),
                    target_requirements: vec![],
                },
                ModeClause {
                    text: "Draw a card.".into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_counter, mode_bounce, mode_tap, mode_draw]),
    )
}

fn mode_counter(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Counter { target: *id }]
}

fn mode_bounce(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let offset = usize::from(
        entry
            .modes
            .first()
            .is_some_and(|m| m.mode_indices.contains(&0)),
    );
    let Some(TargetChoice::Object(id)) = entry.targets.targets.get(offset) else {
        return Vec::new();
    };
    vec![Effect::ReturnToHand { target: *id }]
}

fn mode_tap(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent);
    let ids = script::ids_matching(state, &filter, entry.controller);
    vec![Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::Tap {
            target: NULL_OBJECT_ID,
        }),
    }]
}

fn mode_draw(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: entry.controller,
        count: 1,
    }]
}
