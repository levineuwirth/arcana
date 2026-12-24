// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Worldslayer — `{5}` artifact — Equipment.
//! "Whenever equipped creature deals combat damage to a player,
//! destroy all permanents other than this Equipment."
//! "Equip {5}"
//!
//! The Equip half is real (`with_equip`), and the trigger is the equipped
//! creature's combat damage. The effect is a GAP: it was suppressed while
//! the trigger fired for every creature (A1.5is) and is still to be written.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Worldslayer");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{5}").expect("valid cost"))
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::DamageDealt {
                        source_filter: ObjectFilter::this_object(),
                        target_filter: TargetFilter::Player,
                        combat_only: true,
                    }),
                },
                intervening_if: None,
                effect: destroy_everything_else,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "…destroy all permanents other than this Equipment."
fn destroy_everything_else(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: suppressed while the condition fired for any creature's combat
    // damage. It is now the equipped creature's alone (A1.5is); the
    // destroy-all is still to be written.
    Vec::new()
}
