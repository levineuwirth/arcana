// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Calming Licid — `{2}{W}` 2/2 white Licid.
//!
//! {W}, {T}: This creature loses this ability and becomes an Aura
//! enchantment with enchant creature. Attach it to target creature.
//! You may pay {W} to end this effect.
//! Enchanted creature can't attack.
//!
//! The Licid mechanic (a creature turning itself into an attached Aura,
//! losing its activated ability, with a {W}-to-detach rider) has no
//! expressible shape in the demonstrated API. The activated ability is
//! registered with its real cost and target, but the become-an-Aura-and-attach
//! body is GAP'd. "Enchanted creature can't attack" is a printed static that
//! follows what the Licid is attached to: inert until then.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::TargetRequirement;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Calming Licid");
    let licid = reg.interner_mut().intern("Licid");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(licid);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    // "Enchanted creature can't attack." It follows whatever the Licid is attached
    // to, so it does nothing until the Licid ability below is modeled.
    let cant_attack = vec![ContinuousEffect::attached_cant_attack(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(cant_attack)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{W}, {T}: This creature loses this ability and becomes an Aura enchantment with enchant creature. Attach it to target creature. You may pay {W} to end this effect.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{W}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: licid_attach,
            }),
    )
}

fn licid_attach(
    _state: &GameState,
    _ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: Licid mechanic — creature becomes an Aura, loses this
    // ability, attaches to the target, with a {W}-to-detach rider. No
    // expressible shape.
    Vec::new()
}
