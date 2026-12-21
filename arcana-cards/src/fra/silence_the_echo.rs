// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Silence the Echo — `{1}{B}` sorcery.
//! "As an additional cost to cast this spell, sacrifice a creature or
//! planeswalker or pay {3}. Destroy target creature or planeswalker."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, SpellAbilityDef, SpellAdditionalCost,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Silence the Echo");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let creature_or_pw = ObjectFilter::permanent()
        .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER));
    reg.register(
        CardDefinition::new(name, chars)
            .with_additional_cost(SpellAdditionalCost::either(
                SpellAdditionalCost::sacrifice(creature_or_pw.clone(), 1),
                SpellAdditionalCost::pay_mana(ManaCost::parse("{3}").expect("valid cost")),
            ))
            .with_spell_ability(SpellAbilityDef {
                text: "As an additional cost to cast this spell, sacrifice a creature or \
                       planeswalker or pay {3}.\nDestroy target creature or planeswalker."
                    .into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(creature_or_pw),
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
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DestroyPermanent { target: *id }]
}
