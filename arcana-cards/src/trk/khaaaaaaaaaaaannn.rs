// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Khaaaaaaaaaaaannn! — `{X}{R}` instant.
//!
//! Khaaaaaaaaaaaannn! deals twice X damage to target creature. If that creature
//! would die this turn, exile it instead.

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Khaaaaaaaaaaaannn!");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{X}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Khaaaaaaaaaaaannn! deals twice X damage to target creature. If that creature \
                   would die this turn, exile it instead."
                .into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let amount = entry.x_value.unwrap_or(0).saturating_mul(2);
    let mut effects = Vec::new();
    if amount > 0 {
        effects.push(Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(*id),
            amount,
        });
    }
    effects.push(Effect::InstallReplacementEffect {
        effect: Box::new(ReplacementEffect {
            source: entry.source,
            id: 0,
            condition: ReplacementCondition::WouldDieSpecific { object_id: *id },
            kind: ReplacementKind::ExileInsteadOfDying,
            is_self_replacement: false,
            duration: ReplacementDuration::EndOfTurn,
            state_gate: None,
        }),
    });
    effects
}
