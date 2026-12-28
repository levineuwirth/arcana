// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Redemption Arc — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature has indestructible and is goaded.
//!  {1}{W}: Exile enchanted creature."
//!
//! Indestructible and the goad are one static ability: `attached_keyword`
//! and `attached_goad`, whose goading player is this Aura's controller for
//! as long as it is attached (CR 701.15b). "{1}{W}: Exile enchanted
//! creature" is the Aura's own activated ability, so its controller is the
//! one who can activate it.

use arcana_core::effects::{Effect, KeywordAbility};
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
    let name = reg.interner_mut().intern("Redemption Arc");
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
    // "Enchanted creature has indestructible and is goaded."
    let attached = vec![
        ContinuousEffect::attached_keyword(NULL_OBJECT_ID, KeywordAbility::Indestructible, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_goad(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(attached)
            .with_enchant(TargetFilter::Creature)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{W}: Exile enchanted creature.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{W}").expect("valid cost"),
                    ..Default::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: exile_host,
            }),
    )
}

/// "{1}{W}: Exile enchanted creature." The Aura's own ability: its
/// controller activates it, not the creature's.
/// If the Aura has left before this resolves, the creature it was on
/// is still exiled (CR 608.2h).
fn exile_host(
    state: &GameState,
    ctx: &ActivationContext,
    _: &CardRegistry,
) -> Vec<Effect> {
    let Some(host) = state.object_or_lki(ctx.source).and_then(|o| o.attached_to) else {
        return Vec::new();
    };
    vec![Effect::ExilePermanent { target: host }]
}
