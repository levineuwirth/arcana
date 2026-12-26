// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Aggravate — `{3}{R}{R}` instant. "Aggravate deals 1 damage to each
//! creature target player controls. Each creature dealt damage this
//! way attacks this turn if able." Emits the damage and installs an
//! end-of-turn `must_attack` on each damaged creature (CR 508.1a).

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Aggravate");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Aggravate deals 1 damage to each creature target player controls. Each creature dealt damage this way attacks this turn if able.".into(),
                target_requirements: vec![TargetRequirement::target_player()],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Player(p) = target else { return Vec::new(); };
    let p = *p;
    let ids = script::ids_matching(state, &ObjectFilter::creature().controlled_by(ControllerConstraint::You), p);
    // Deal 1 to each, then force each damaged creature to attack this turn
    // (CR 508.1a) via an end-of-turn must_attack continuous effect.
    let mut effects = Vec::with_capacity(ids.len() * 2);
    for &id in &ids {
        effects.push(Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(id),
            amount: 1,
        });
    }
    for &id in &ids {
        effects.push(Effect::InstallContinuousEffect {
            effect: ContinuousEffect::must_attack(entry.source, id, Duration::EndOfTurn),
        });
    }
    effects
}
