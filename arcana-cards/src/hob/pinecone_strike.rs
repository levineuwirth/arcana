// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pinecone Strike — `{1}{R}` instant.
//! "Choose one or both —
//! • Pinecone Strike deals 3 damage to target creature. If that creature would die
//!   this turn, exile it instead.
//! • Destroy target artifact token."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ILLEGAL_TARGET_ID};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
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
    let name = reg.interner_mut().intern("Pinecone Strike");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one or both — Pinecone Strike deals 3 damage to target creature. If that creature would die this turn, exile it instead; or destroy target artifact token.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 2,
            clauses: vec![
                ModeClause {
                    text: "Pinecone Strike deals 3 damage to target creature. If that creature would die this turn, exile it instead.".into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                },
                ModeClause {
                    text: "Destroy target artifact token.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent()
                                .with_types(TypeLine::ARTIFACT.into())
                                .tokens_only(),
                        ),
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
            .with_mode_effects(vec![mode_burn_exile, mode_destroy_artifact_token]),
    )
}

fn mode_burn_exile(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    if *id == ILLEGAL_TARGET_ID {
        return Vec::new();
    }
    vec![
        Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(*id),
            amount: 3,
        },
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
    ]
}

fn mode_destroy_artifact_token(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let idx = usize::from(
        entry
            .modes
            .first()
            .is_some_and(|m| m.mode_indices.contains(&0)),
    );
    let Some(TargetChoice::Object(id)) = entry.targets.targets.get(idx) else {
        return Vec::new();
    };
    if *id == ILLEGAL_TARGET_ID {
        return Vec::new();
    }
    vec![Effect::DestroyPermanent { target: *id }]
}
