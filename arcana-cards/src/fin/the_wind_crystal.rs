// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Wind Crystal — `{2}{W}{W}` Legendary Artifact (FIN).
//! "White spells you cast cost {1} less to cast."
//! "If you would gain life, you gain twice that much life instead."
//! "{4}{W}{W}, {T}: Creatures you control gain flying and lifelink until end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Wind Crystal");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ARTIFACT.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::spell_cost_modifier(
                NULL_OBJECT_ID,
                ObjectFilter::new().with_colors(ColorSet::white()),
                ControllerConstraint::You,
                -1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldGainLife {
                    player: ControllerConstraint::You,
                },
                kind: ReplacementKind::MultiplyLifeGain(2),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}{W}{W}, {T}: Creatures you control gain flying and lifelink until end of turn."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}{W}{W}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: grant_flying_and_lifelink,
            }),
    )
}

fn grant_flying_and_lifelink(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let ids = script::ids_matching(state, &filter, ctx.controller);
    let mut effects = Vec::with_capacity(ids.len() * 2);
    for target in ids {
        effects.push(Effect::GrantKeyword {
            target,
            keyword: KeywordAbility::Flying,
            duration: Duration::EndOfTurn,
        });
        effects.push(Effect::GrantKeyword {
            target,
            keyword: KeywordAbility::Lifelink,
            duration: Duration::EndOfTurn,
        });
    }
    effects
}
