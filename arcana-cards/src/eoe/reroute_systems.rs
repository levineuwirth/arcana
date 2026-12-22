// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Reroute Systems — `{W}` Instant.
//! "Choose one —
//! • Target artifact or creature gains indestructible until end of turn.
//! • Reroute Systems deals 2 damage to target tapped creature."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Reroute Systems");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one — Target artifact or creature gains indestructible until end of turn; or Reroute Systems deals 2 damage to target tapped creature.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Target artifact or creature gains indestructible until end of turn."
                        .into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent().with_types_any(TypeLine(
                                TypeLine::ARTIFACT | TypeLine::CREATURE,
                            )),
                        ),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Reroute Systems deals 2 damage to target tapped creature.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(ObjectFilter::creature().tapped_only()),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_indestructible, mode_damage]),
    )
}

fn mode_indestructible(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::GrantKeyword {
        target: *id,
        keyword: KeywordAbility::Indestructible,
        duration: Duration::EndOfTurn,
    }]
}

fn mode_damage(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: entry.source,
        target: DamageTarget::Object(*id),
        amount: 2,
    }]
}
