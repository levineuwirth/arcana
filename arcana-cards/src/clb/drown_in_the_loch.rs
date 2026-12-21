// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Drown in the Loch — `{U}{B}` instant, "Choose one — Counter target spell
//! with mana value less than or equal to the number of cards in its
//! controller's graveyard; or destroy target creature with mana value less than
//! or equal to the number of cards in its controller's graveyard."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Drown in the Loch");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}{B}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n• Counter target spell with mana value less than or equal to the number of cards in its controller's graveyard.\n• Destroy target creature with mana value less than or equal to the number of cards in its controller's graveyard.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Counter target spell with mana value less than or equal to the number of cards in its controller's graveyard.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Spell(ObjectFilter {
                            custom: Some(mv_le_controller_graveyard),
                            ..ObjectFilter::default()
                        }),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Destroy target creature with mana value less than or equal to the number of cards in its controller's graveyard.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(ObjectFilter {
                            types: Some(TypeLine::CREATURE.into()),
                            custom: Some(mv_le_controller_graveyard),
                            ..ObjectFilter::default()
                        }),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_counter, mode_destroy]),
    )
}

fn mv_le_controller_graveyard(obj: &GameObject, state: &GameState) -> bool {
    state.mana_value_of(obj) <= script::graveyard_size(state, obj.controller)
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

fn mode_destroy(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
