// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Louisoix's Sacrifice — `{U}` Instant.
//! "As an additional cost to cast this spell, sacrifice a legendary creature
//! or pay `{2}`.
//! Counter target activated ability, triggered ability, or noncreature spell."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
    SpellAdditionalCost,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Louisoix's Sacrifice");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let legendary_creature = ObjectFilter::creature()
        .with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY));
    reg.register(
        CardDefinition::new(name, chars)
            .with_additional_cost(SpellAdditionalCost::either(
                SpellAdditionalCost::sacrifice(legendary_creature, 1),
                SpellAdditionalCost::pay_mana(
                    ManaCost::parse("{2}").expect("valid cost"),
                ),
            ))
            .with_spell_ability(SpellAbilityDef {
                text: "Counter target activated ability, triggered ability, or noncreature spell."
                    .into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![
                        ModeClause {
                            text: "Counter target noncreature spell.".into(),
                            target_requirements: vec![TargetRequirement {
                                filter: TargetFilter::Spell(
                                    ObjectFilter::new()
                                        .without_types(TypeLine::CREATURE.into()),
                                ),
                                count: TargetCount::Exactly(1),
                                controller: None,
                            }],
                        },
                        ModeClause {
                            text: "Counter target activated or triggered ability.".into(),
                            target_requirements: vec![TargetRequirement {
                                filter: TargetFilter::AbilityOnStack {
                                    activated: true,
                                    triggered: true,
                                    source_filter: None,
                                },
                                count: TargetCount::Exactly(1),
                                controller: None,
                            }],
                        },
                    ],
                }),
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
    vec![Effect::Counter { target: *id }]
}
