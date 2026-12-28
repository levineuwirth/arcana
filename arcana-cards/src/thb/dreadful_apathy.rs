// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dreadful Apathy — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack or block.
//! {2}{W}: Exile enchanted creature."
//!
//! Pacifism-style restriction (two `attached_cant_*` markers) plus the
//! Aura's own activated ability that exiles `source.attached_to`.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dreadful Apathy");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature can't attack or block."
    let restriction = vec![
        ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_block(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(restriction)
            .with_enchant(TargetFilter::Creature)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{W}: Exile enchanted creature.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{W}").expect("valid cost"),
                    ..Default::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: exile_enchanted,
            }),
    )
}

fn exile_enchanted(
    state: &GameState,
    ctx: &ActivationContext,
    _: &CardRegistry,
) -> Vec<Effect> {
    let Some(host) = state.objects.get(ctx.source).and_then(|o| o.attached_to)
    else {
        return Vec::new();
    };
    vec![Effect::ExilePermanent { target: host }]
}
