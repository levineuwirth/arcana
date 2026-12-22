// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rod of Spanking — `{1}` artifact (Unhinged).
//! "{2}, {T}: This artifact deals 1 damage to target player. Then
//! untap this artifact unless that player says \"Thank you, sir. May I
//! have another?\""
//!
//! The damage half is real; the say-the-phrase untap rider is an
//! Un-set out-of-game action with no engine representation (GAP'd).

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rod of Spanking");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(
            ActivatedAbilityDef {
                text: "{2}, {T}: This artifact deals 1 damage to target \
                       player. Then untap this artifact unless that player \
                       says \"Thank you, sir. May I have another?\""
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_player()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: spank,
            },
        ),
    )
}

fn spank(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(p)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    // GAP: "Then untap this artifact unless that player says 'Thank you,
    // sir. May I have another?'" — Un-set out-of-game speech action; the
    // conditional untap rider is not modeled.
    vec![Effect::DealDamage {
        target: DamageTarget::Player(*p),
        amount: 1,
        source: ctx.source,
    }]
}
