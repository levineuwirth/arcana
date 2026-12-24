// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Worldslayer — `{5}` artifact — Equipment.
//! "Whenever equipped creature deals combat damage to a player,
//! destroy all permanents other than this Equipment."
//! "Equip {5}"
//!
//! The trigger is the equipped creature's combat damage. Everything else
//! on the battlefield is destroyed at once, lands and the equipped creature
//! included; a Worldslayer that has left by then still destroys the rest.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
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
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let others: Vec<_> = script::ids_matching(state, &ObjectFilter::permanent(), trig.controller)
        .into_iter()
        .filter(|&id| id != trig.source)
        .collect();
    vec![Effect::ForEach {
        targets: others,
        effect: Box::new(Effect::DestroyPermanent {
            target: arcana_core::objects::NULL_OBJECT_ID,
        }),
    }]
}
