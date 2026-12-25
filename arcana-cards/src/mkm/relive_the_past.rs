// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Relive the Past — `{5}{G}{W}` sorcery. "Return up to one target
//! artifact card, up to one target land card, and up to one target
//! non-Aura enchantment card from your graveyard to the battlefield.
//! They are 5/5 Elemental creatures in addition to their other
//! types."

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Relive the Past");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Return up to one target artifact card, up to one target land card, and up to one target non-Aura enchantment card from your graveyard to the battlefield. They are 5/5 Elemental creatures in addition to their other types.".into(),
            target_requirements: vec![
                TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::new().with_types(TypeLine::ARTIFACT.into()),
                    },
                    count: TargetCount::UpTo(1),
                    controller: Some(ControllerConstraint::You),
                },
                TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::new().with_types(TypeLine::LAND.into()),
                    },
                    count: TargetCount::UpTo(1),
                    controller: Some(ControllerConstraint::You),
                },
                TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::new()
                            .with_types(TypeLine::ENCHANTMENT.into()),
                    },
                    count: TargetCount::UpTo(1),
                    controller: Some(ControllerConstraint::You),
                },
            ],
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
    let mut kinds = SubtypeSet::default();
    for kind in ["Elemental"] {
        if let Some(sym) = reg.interner().lookup(kind) { kinds.0.insert(sym); }
    }
    entry
        .targets
        .targets
        .iter()
        .filter_map(|t| {
            let TargetChoice::Object(id) = t else { return None; };
            let kinds = kinds.clone();
            Some(Effect::ReturnFromGraveyardAs {
                target: *id,
                controller: None,
                tapped: false,
                transformed: false,
                counters: Vec::new(),
                // "They are 5/5 Elemental creatures in addition to their other types."
                becomes: vec![
                    Effect::InstallContinuousEffect { effect: ContinuousEffect::add_type(NULL_OBJECT_ID, NULL_OBJECT_ID, TypeLine::CREATURE.into(), Duration::WhileSourceOnBattlefield) },
                    Effect::InstallContinuousEffect { effect: ContinuousEffect::add_subtypes(NULL_OBJECT_ID, NULL_OBJECT_ID, kinds, Duration::WhileSourceOnBattlefield) },
                    Effect::InstallContinuousEffect { effect: ContinuousEffect::set_pt(NULL_OBJECT_ID, NULL_OBJECT_ID, 5, 5, Duration::WhileSourceOnBattlefield) },
                ],
            })
        })
        .collect()
}
