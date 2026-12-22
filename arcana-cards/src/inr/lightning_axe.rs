// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Lightning Axe — `{R}` Instant (red).
//! "As an additional cost to cast this spell, discard a card or pay {5}.
//! Lightning Axe deals 5 damage to target creature."
//!
//! Oracle text checked against Scryfall (`inr`). The mandatory either/or
//! additional cost is declared via [`SpellAdditionalCost::either`] (CR
//! 118.8 / 601.2f).

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef, SpellAdditionalCost};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Lightning Axe");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_additional_cost(SpellAdditionalCost::either(
                SpellAdditionalCost::discard(1),
                SpellAdditionalCost::pay_mana(ManaCost::parse("{5}").expect("valid cost")),
            ))
            .with_spell_ability(SpellAbilityDef {
                text: "As an additional cost to cast this spell, discard a card or pay {5}.\n\
                       Lightning Axe deals 5 damage to target creature."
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
    let Some(TargetChoice::Object(target)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*target),
        amount: 5,
    }]
}
