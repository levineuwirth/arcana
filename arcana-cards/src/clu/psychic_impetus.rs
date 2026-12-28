// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Psychic Impetus — `{2}{U}` enchantment — Aura.
//! "Enchant creature. Enchanted creature gets +2/+2 and is goaded.
//!  Whenever enchanted creature attacks, you scry 2."
//!
//! The +2/+2 and the goad are one static ability: `attached_pt` and
//! `attached_goad`, whose goading player is this Aura's controller for as
//! long as it is attached (CR 701.15b). The host-attack scry wraps
//! SelfAttacks; on resolution the Aura's controller scries 2.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Psychic Impetus");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    // "Enchanted creature gets +2/+2 and is goaded."
    let attached = vec![
        ContinuousEffect::attached_pt(NULL_OBJECT_ID, 2, 2, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_goad(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(attached)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::SelfAttacks),
                },
                intervening_if: None,
                effect: on_host_attacks,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_host_attacks(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Scry {
        player: trig.controller,
        count: 2,
    }]
}
