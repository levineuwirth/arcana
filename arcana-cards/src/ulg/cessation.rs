// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cessation — `{2}{W}` enchantment — Aura.
//! "Enchant creature. Enchanted creature can't attack. When this Aura is
//!  put into a graveyard from the battlefield, return it to its owner's
//!  hand."
//!
//! The can't-attack restriction is a printed static (`attached_cant_attack`).
//! The return is a `SelfPutIntoGraveyardFromBattlefield` trigger: the engine
//! finds the card in the graveyard, and nothing returns once it has left.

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
    let name = reg.interner_mut().intern("Cessation");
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
    // "Enchanted creature can't attack."
    let cant_attack = vec![ContinuousEffect::attached_cant_attack(
        NULL_OBJECT_ID,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(cant_attack)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfPutIntoGraveyardFromBattlefield,
                intervening_if: None,
                effect: return_to_owner,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "When this Aura is put into a graveyard from the battlefield, return it to
/// its owner's hand." `trig.source` is the id it had on the battlefield: the
/// engine finds the card in the graveyard, and nothing returns once it has
/// left.
fn return_to_owner(_state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::ReturnFromGraveyardToHand { target: trig.source }]
}
