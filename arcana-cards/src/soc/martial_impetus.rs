// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Martial Impetus — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature gets +1/+1 and is goaded.
//!  Whenever enchanted creature attacks, each other creature that's
//!  attacking one of your opponents gets +1/+1 until end of turn."
//!
//! The +1/+1 and the goad are one static ability: `attached_pt` and
//! `attached_goad`, whose goading player is this Aura's controller for as
//! long as it is attached (CR 701.15b). The host-attack trigger pumps each
//! other creature attacking a player other than the Aura's controller.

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
    let name = reg.interner_mut().intern("Martial Impetus");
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
    // "Enchanted creature gets +1/+1 and is goaded."
    let attached = vec![
        ContinuousEffect::attached_pt(NULL_OBJECT_ID, 1, 1, Duration::WhileSourceOnBattlefield),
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

/// "Whenever enchanted creature attacks, each other creature that's
/// attacking one of your opponents gets +1/+1 until end of turn." "Your"
/// is this Aura's controller; a creature attacking a planeswalker or a
/// battle is not attacking a player.
fn on_host_attacks(
    state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    let host = state.object_or_lki(trig.source).and_then(|o| o.attached_to);
    let Some(combat) = state.combat.as_ref() else { return Vec::new() };
    combat.attackers.iter()
        .filter(|a| Some(a.object_id) != host
            && a.defending_planeswalker.is_none()
            && a.defending_player != trig.controller)
        .map(|a| Effect::Pump {
            target: a.object_id,
            power: 1,
            toughness: 1,
            duration: Duration::EndOfTurn,
            keywords: Vec::new(),
        })
        .collect()
}
