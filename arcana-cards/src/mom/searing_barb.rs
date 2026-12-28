// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Searing Barb — `{2}{R}` sorcery. Deals 2 damage to any target. If it's
//! a creature, it can't block this turn. Incubate 1. (Incubate and its
//! transforming token are not modeled.)

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Searing Barb");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Searing Barb deals 2 damage to any target. If it's a creature, it can't block this turn. Incubate 1.".into(),
            target_requirements: vec![TargetRequirement::any_target()],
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
    let dt = match target {
        TargetChoice::Object(id) => DamageTarget::Object(*id),
        TargetChoice::Player(p) => DamageTarget::Player(*p),
        TargetChoice::ObjectOrPlayer(o) => match o {
            ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
            ObjectOrPlayer::Player(p) => DamageTarget::Player(*p),
        },
    };
    // A creature dealt this damage can't block this turn.
    let creature = match &dt {
        DamageTarget::Object(id) if state.objects.get(*id).is_some_and(|o| o.is_creature()) => Some(*id),
        _ => None,
    };
    // GAP: "Incubate 1" Phyrexian transforming token not modeled.
    let mut effects = vec![Effect::DealDamage {
        source: entry.source,
        target: dt,
        amount: 2,
    }];
    if let Some(id) = creature {
        effects.push(Effect::ForbidBlocking {
            target: id,
            duration: Duration::EndOfTurn,
        });
    }
    effects
}
