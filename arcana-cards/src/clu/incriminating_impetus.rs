// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Incriminating Impetus — `{2}{B/R}` enchantment — Aura.
//! "Enchant creature. When this Aura enters, suspect enchanted creature.
//!  (It has menace and can't block.) Enchanted creature gets +2/+2 and is
//!  goaded."
//!
//! The enters trigger suspects the enchanted creature (`Effect::Suspect`).
//! The +2/+2 and the goad are one static ability: `attached_pt` and
//! `attached_goad`, whose goading player is this Aura's controller for as
//! long as it is attached (CR 701.15b).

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
    let name = reg.interner_mut().intern("Incriminating Impetus");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B/R}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::red(),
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
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_suspect,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "When this Aura enters, suspect enchanted creature." Suspected stays
/// with the creature after the Aura has gone (CR 701.60).
/// If the Aura has left before this resolves, the creature it was on is
/// still suspected (CR 608.2h).
fn etb_suspect(state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    let Some(host) = state.object_or_lki(trig.source).and_then(|o| o.attached_to) else {
        return Vec::new();
    };
    vec![Effect::Suspect { target: host }]
}
