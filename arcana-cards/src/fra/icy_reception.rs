// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Icy Reception — `{1}{U}` Instant.
//! "Choose one —
//! • Counter target creature or legendary spell unless its controller pays {3}.
//! • Target creature gets -5/-0 until end of turn."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Icy Reception");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Choose one — Counter target creature or legendary spell unless its controller pays {3}; or target creature gets -5/-0 until end of turn.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Counter target creature or legendary spell unless its controller pays {3}.".into(),
                            target_requirements: vec![TargetRequirement {
                                filter: TargetFilter::Spell(ObjectFilter {
                                    custom: Some(is_creature_or_legendary),
                                    ..ObjectFilter::default()
                                }),
                                count: TargetCount::Exactly(1),
                                controller: None,
                            }],
                        },
                        ModeClause {
                            text: "Target creature gets -5/-0 until end of turn.".into(),
                            target_requirements: vec![TargetRequirement::target_creature()],
                        },
                    ],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![mode_counter, mode_shrink]),
    )
}

fn is_creature_or_legendary(obj: &GameObject, _state: &GameState) -> bool {
    obj.characteristics.types.is_creature() || obj.characteristics.supertypes.is_legendary()
}

fn mode_counter(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::CounterUnlessPays {
        target: *id,
        cost: ManaCost::parse("{3}").expect("valid cost"),
    }]
}

fn mode_shrink(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Pump {
        target: *id,
        power: -5,
        toughness: 0,
        duration: Duration::EndOfTurn,
        keywords: Vec::new(),
    }]
}
