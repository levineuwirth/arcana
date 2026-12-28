// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Wishmonger — `{3}{W}` 3/3 white Unicorn Monger.
//! "{2}: Target creature gains protection from the color of its controller's choice until end of turn.
//! Any player may activate this ability."
//!
//! The target's controller is asked for the color as the ability resolves.
//!
//! GAP: "Any player may activate this ability" — `ActivatedAbilityDef` has no
//! way to let another player activate it, so only its controller can.

use arcana_core::actions::ChoiceFollowUp;
use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::script;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Wishmonger");
    let unicorn = reg.interner_mut().intern("Unicorn");
    let monger = reg.interner_mut().intern("Monger");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(unicorn);
    subtypes.0.insert(monger);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}: Target creature gains protection from the color of its controller's choice until end of turn. Any player may activate this ability.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}").unwrap(),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: grant_protection,
            }),
    )
}

/// The target's controller chooses the color, as the ability resolves
/// (CR 608.2d).
fn grant_protection(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ChooseColor {
        chooser: script::target_controller(state, *id, ctx.controller),
        follow_up: Box::new(ChoiceFollowUp::GrantProtectionFromChosenColor {
            target: *id,
            duration: Duration::EndOfTurn,
        }),
    }]
}
