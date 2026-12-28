// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Contempt — `{1}{U}` enchantment — Aura.
//! "Enchant creature. When enchanted creature attacks, return it and this
//! Aura to their owners' hands at end of combat."
//!
//! Host-attacks trigger (`AttachedCreatureDoes { SelfAttacks }`) schedules
//! one delayed ability of this Aura's for the next end of combat
//! (`Effect::ScheduleDelayedEffectOn`), which returns the creature that
//! attacked and this Aura, each only if it is still the object it was.

use arcana_core::effects::{DelayedWhen, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Contempt");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::SelfAttacks),
                },
                intervening_if: None,
                effect: bounce_both,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn bounce_both(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(host) = trig.attacking_creature() else {
        return Vec::new();
    };
    vec![Effect::ScheduleDelayedEffectOn {
        source: trig.source,
        affected: host,
        controller: trig.controller,
        when: DelayedWhen::NextEndOfCombat,
        effect: return_both,
    }]
}

/// The delayed ability, at end of combat: "return it and this Aura to their
/// owners' hands". Either one that has left the battlefield since is a new
/// object and stays where it is (CR 400.7).
fn return_both(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    trig.affected
        .into_iter()
        .chain([trig.source])
        .filter(|id| script::still_on_battlefield(state, *id))
        .map(|target| Effect::ReturnToHand { target })
        .collect()
}
