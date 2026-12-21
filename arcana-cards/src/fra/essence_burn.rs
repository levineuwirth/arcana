// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Essence Burn — `{1}{R}` instant, "Essence Burn deals 5 damage to target black
//! or green creature or planeswalker. If that permanent would die this turn,
//! exile it instead."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Essence Burn");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Essence Burn deals 5 damage to target black or green creature or \
                   planeswalker. If that permanent would die this turn, exile it instead."
                .into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(ObjectFilter {
                    types_any: Some(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER)),
                    custom: Some(is_black_or_green),
                    ..ObjectFilter::default()
                }),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn is_black_or_green(obj: &GameObject, state: &GameState) -> bool {
    let colors = state
        .characteristics_view(obj.id)
        .map(|c| c.colors)
        .unwrap_or(obj.characteristics.colors);
    (colors.0 & (ColorSet::BLACK | ColorSet::GREEN)) != 0
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::InstallReplacementEffect {
            effect: Box::new(ReplacementEffect {
                source: entry.source,
                id: 0,
                condition: ReplacementCondition::WouldDieSpecific { object_id: *id },
                kind: ReplacementKind::ExileInsteadOfDying,
                is_self_replacement: false,
                duration: ReplacementDuration::EndOfTurn,
                state_gate: None,
            }),
        },
        Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(*id),
            amount: 5,
        },
    ]
}
