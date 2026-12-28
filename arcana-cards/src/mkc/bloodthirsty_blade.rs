// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bloodthirsty Blade — `{2}` artifact — Equipment.
//! "Equipped creature gets +2/+0 and is goaded. {1}: Attach this Equipment
//! to target creature an opponent controls. Activate only as a sorcery."
//!
//! The +2/+0 and the goad are one static ability: `attached_pt` and
//! `attached_goad`, whose goading player is this Equipment's controller for
//! as long as it is attached (CR 701.15b), so the creature it is put on
//! attacks someone other than the Blade's owner when it can. There is no
//! printed `Equip {N}` line; the "{1}: Attach …" ability is its own
//! activated ability, aimed at a creature an opponent controls.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bloodthirsty Blade");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    // Not equip: there is no printed `Equip` line, and this goes on a
    // creature an opponent controls, at sorcery speed.
    // "Equipped creature gets +2/+0 and is goaded."
    let attached = vec![
        ContinuousEffect::attached_pt(NULL_OBJECT_ID, 2, 0, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_goad(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars).with_static(attached).with_activated_ability(ActivatedAbilityDef {
            text: "{1}: Attach this Equipment to target creature an opponent controls. Activate only as a sorcery.".into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{1}").expect("valid cost"),
                ..Default::default()
            },
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Exactly(1),
                controller: Some(ControllerConstraint::Opponent),
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: false,
            face_gate: None,
            effect: attach_to_theirs,
        }),
    )
}

/// "{1}: Attach this Equipment to target creature an opponent controls."
fn attach_to_theirs(
    _state: &GameState,
    ctx: &ActivationContext,
    _: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = ctx.targets.targets.first().and_then(|t| t.object_id()) else {
        return Vec::new();
    };
    vec![Effect::Attach { equipment_or_aura: ctx.source, target }]
}
