// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sawtooth Ogre — `{2}{R}{R}` 3/3 red Creature — Ogre. "Whenever this
//! creature blocks or becomes blocked by a creature, this creature deals
//! 1 damage to that creature at end of combat."
//!
//! The damage is this creature's own delayed ability at the next end of
//! combat, about the other creature and dealt by this one
//! (`Effect::ScheduleDelayedEffectOn`; CR 603.7e).
//! GAP: blocked by several such creatures, this is one trigger that makes a
//! delayed ability for each, where the rules give one trigger for each
//! (CR 509.3d, A1.5kk).

use arcana_core::effects::{DelayedWhen, Effect};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sawtooth Ogre");
    let ogre = reg.interner_mut().intern("Ogre");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(ogre);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfBlocksOrBecomesBlocked,
                intervening_if: None,
                effect: deal_one_damage_to_other_combatant,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "This creature deals 1 damage to that creature at end of combat": this
/// creature's delayed ability, one for each creature on the other side.
fn deal_one_damage_to_other_combatant(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    script::other_combatants(state, trig, &ObjectFilter::creature())
        .into_iter()
        .map(|creature| Effect::ScheduleDelayedEffectOn {
            source: trig.source,
            affected: creature,
            controller: trig.controller,
            when: DelayedWhen::NextEndOfCombat,
            effect: one_damage,
        })
        .collect()
}

/// The delayed ability, at end of combat. A creature that has left the
/// battlefield since is a new object and is dealt nothing (CR 400.7).
fn one_damage(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(creature) = trig.affected.filter(|id| script::still_on_battlefield(state, *id)) else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        target: DamageTarget::Object(creature),
        amount: 1,
        source: trig.source,
    }]
}
