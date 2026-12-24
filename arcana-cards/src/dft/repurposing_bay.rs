// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Repurposing Bay — `{2}{U}` Artifact.
//! "{2}, {T}, Sacrifice another artifact: Search your library for an artifact
//! card with mana value equal to 1 plus the sacrificed artifact's mana value,
//! put that card onto the battlefield, then shuffle. Activate only as a
//! sorcery."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Repurposing Bay");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{2}, {T}, Sacrifice another artifact: Search your library for an artifact card with mana value equal to 1 plus the sacrificed artifact's mana value, put that card onto the battlefield, then shuffle. Activate only as a sorcery.".into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{2}").expect("valid cost"),
                tap: true,
                sacrifice_other: Some(
                    ObjectFilter::permanent()
                        .with_types(TypeLine::ARTIFACT.into())
                        .excluding_source(),
                ),
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: false,
            face_gate: None,
            effect: pod_artifact,
        }),
    )
}

fn pod_artifact(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(&sac_id) = ctx.sacrificed.first() else {
        return Vec::new();
    };
    let sac_mv = state
        .last_known_characteristics(sac_id)
        .or_else(|| state.object_or_lki(sac_id).map(|o| &o.characteristics))
        .map_or(0, |c| c.mana_value());
    vec![Effect::TutorToBattlefield {
        player: ctx.controller,
        filter: ObjectFilter::new()
            .with_types(TypeLine::ARTIFACT.into())
            .with_exact_cmc(sac_mv.saturating_add(1)),
        tapped: false,
    }]
}
