// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Deadly Precision — `{B}` sorcery.
//! "As an additional cost to cast this spell, pay {4} or sacrifice an artifact or
//! creature.
//! Destroy target creature."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, SpellAbilityDef, SpellAdditionalCost,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Deadly Precision");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let artifact_or_creature = ObjectFilter::permanent()
        .with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE));
    reg.register(
        CardDefinition::new(name, chars)
            .with_additional_cost(SpellAdditionalCost::either(
                SpellAdditionalCost::pay_mana(ManaCost::parse("{4}").expect("valid cost")),
                SpellAdditionalCost::sacrifice(artifact_or_creature, 1),
            ))
            .with_spell_ability(SpellAbilityDef {
                text: "As an additional cost to cast this spell, pay {4} or sacrifice an \
                       artifact or creature.\nDestroy target creature."
                    .into(),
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
    vec![Effect::DestroyPermanent { target: *id }]
}
