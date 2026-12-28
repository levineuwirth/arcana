// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mindmelter — `{1}{U}{B}` 2/2 Eldrazi Drone with Devoid (colorless).
//! "Devoid (This card has no color.)
//! This creature can't be blocked.
//! {3}{C}: Target opponent exiles a card from their hand. Activate only as a
//! sorcery."
//!
//! Devoid sets the card colorless. "This creature can't be blocked" is a
//! printed static. The
//! activated ability keeps its `{3}{C}` cost and opponent target, but its
//! effect ("that opponent exiles a card from their hand") is GAP'd — there is
//! no exile-a-card-from-hand primitive.

use arcana_core::effects::Effect;
use arcana_core::layers::{Duration, ContinuousEffect, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mindmelter");
    let eldrazi = reg.interner_mut().intern("Eldrazi");
    let drone = reg.interner_mut().intern("Drone");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(eldrazi);
    subtypes.0.insert(drone);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{B}").expect("valid cost")),
        // Devoid — the card has no color.
        colors: ColorSet::colorless(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    // "This creature can't be blocked."
    let unblockable = vec![ContinuousEffect::conditional_self(
        NULL_OBJECT_ID,
        SourceCondition::Always,
        SelfModification::CantBeBlocked,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(unblockable)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{3}{C}: Target opponent exiles a card from their hand. \
                       Activate only as a sorcery."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{3}{C}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Player,
                    count: TargetCount::Exactly(1),
                    controller: Some(ControllerConstraint::Opponent),
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                // "Activate only as a sorcery."
                is_instant_speed: false,
                face_gate: None,
                effect: opponent_exiles_from_hand,
            }),
    )
}

fn opponent_exiles_from_hand(
    _state: &GameState,
    _ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "target opponent exiles a card from their hand" — no exile-a-card-
    // from-hand primitive (Discard is not exile, and the chosen-card-stays-
    // exiled semantics has no hook).
    Vec::new()
}
