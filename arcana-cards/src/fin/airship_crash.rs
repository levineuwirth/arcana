// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Airship Crash — `{2}{G}` green instant.
//! "Destroy target artifact, enchantment, or creature with flying."
//! "Cycling {2}"

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Airship Crash");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        keywords: vec![KeywordAbility::Cycling(
            ManaCost::parse("{2}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Destroy target artifact, enchantment, or creature with flying.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(ObjectFilter {
                    custom: Some(artifact_enchantment_or_flier),
                    ..ObjectFilter::permanent().with_types_any(TypeLine(
                        TypeLine::ARTIFACT | TypeLine::ENCHANTMENT | TypeLine::CREATURE,
                    ))
                }),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn artifact_enchantment_or_flier(obj: &GameObject, state: &GameState) -> bool {
    let types = state
        .characteristics_view(obj.id)
        .map(|c| c.types)
        .unwrap_or(obj.characteristics.types);
    if types.is_artifact() || types.is_enchantment() {
        return true;
    }
    types.is_creature() && state.has_keyword(obj.id, &KeywordAbility::Flying)
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
