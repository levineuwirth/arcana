// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pyrophobia — `{1}{R}` sorcery. "Pyrophobia deals 3 damage to target
//! creature. Cowards can't block this turn."
//! The second sentence is a filtered restriction until end of turn, so it
//! also holds a creature that becomes a Coward later (CR 611.2c).

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pyrophobia");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Pyrophobia deals 3 damage to target creature. Cowards can't block this turn.".into(),
            target_requirements: vec![TargetRequirement::target_creature()],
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
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let mut effects = vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*id),
        amount: 3,
    }];
    // "Cowards can't block this turn."
    // A rule for the turn, not a change to the creatures there: it also
    // holds one that arrives later (CR 611.2c).
    if let Some(coward) = reg.interner().lookup("Coward") {
        effects.push(Effect::InstallContinuousEffect {
            effect: ContinuousEffect::filtered_cant_block(
                entry.source,
                ObjectFilter::creature().with_subtype_sym(coward),
                Duration::EndOfTurn,
            ),
        });
    }
    effects
}
