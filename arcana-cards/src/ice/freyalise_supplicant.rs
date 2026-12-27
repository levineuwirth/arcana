// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Freyalise Supplicant — `{1}{G}` 1/1 green Human Cleric.
//! "{T}, Sacrifice a red or white creature: This creature deals damage to
//! any target equal to half the sacrificed creature's power, rounded down."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Freyalise Supplicant");
    let human = reg.interner_mut().intern("Human");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(cleric);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Sacrifice a red or white creature: This creature deals damage to any target equal to half the sacrificed creature's power, rounded down.".into(),
                cost: ActivationCost {
                    tap: true,
                    sacrifice_other: Some(ObjectFilter { custom: Some(red_or_white), ..ObjectFilter::creature() }),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::any_target()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: half_power_damage,
            }),
    )
}

fn half_power_damage(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(&paid) = ctx.sacrificed.first() else { return Vec::new() };
    let x = script::power_of(state, paid).max(0) as u32;
    let target = match ctx.targets.targets.first() {
        Some(TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id))) => DamageTarget::Object(*id),
        Some(TargetChoice::Player(p) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p))) => DamageTarget::Player(*p),
        None => return Vec::new(),
    };
    vec![Effect::DealDamage { target, amount: x / 2, source: ctx.source }]
}

/// "A red or white creature": a filter's colors must all be there, so the
/// "or" is asked of the creature as it is now.
fn red_or_white(object: &GameObject, state: &GameState) -> bool {
    let colors = state.compute_characteristics(object.id).map_or(object.characteristics.colors, |c| c.colors);
    colors.0 & (ColorSet::red().0 | ColorSet::white().0) != 0
}
