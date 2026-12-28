// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Infernal Medusa — `{3}{B}{B}` 2/4 Gorgon.
//!
//! * Whenever this creature blocks a creature, destroy that creature at end of
//!   combat. → `SelfBlocks`, about the attacker it blocked.
//! * Whenever this creature becomes blocked by a non-Wall creature, destroy
//!   that creature at end of combat. → `SelfBecomesBlockedBy` a non-Wall
//!   creature, about each such blocker.
//!
//! Each schedules the destruction for the next end of combat as this
//! creature's own delayed ability about the other creature
//! (`Effect::DelayedActionOn`, `DelayedAction::Destroy`; CR 603.7e).
//! GAP: blocked by several such creatures, this is one trigger that makes a
//! delayed ability for each, where the rules give one trigger for each
//! (CR 509.3d, A1.5kk).
//! GAP: the kind of creature is read again as the trigger resolves, so one
//! that changed kind in between is left out; the rules read it as blockers
//! are declared (CR 509.3f).

use arcana_core::effects::{DelayedAction, DelayedWhen, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Infernal Medusa");
    let gorgon = reg.interner_mut().intern("Gorgon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(gorgon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    let _wall = reg.interner_mut().intern("Wall");
    let by = non_wall(reg);
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfBlocks,
                intervening_if: None,
                effect: destroy_blocked_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfBecomesBlockedBy { filter: by },
                intervening_if: None,
                effect: destroy_non_wall_blocker,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "Destroy that creature at end of combat": this creature's delayed ability,
/// one for each creature on the other side that the trigger is about.
fn destroy_blocked_creature(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    script::other_combatants(state, trig, &ObjectFilter::creature())
        .into_iter()
        .map(|creature| Effect::DelayedActionOn {
            source: trig.source,
            affected: creature,
            controller: trig.controller,
            when: DelayedWhen::NextEndOfCombat,
            action: DelayedAction::Destroy,
        })
        .collect()
}

/// "Destroy that creature at end of combat": this creature's delayed ability,
/// one for each creature on the other side that the trigger is about.
fn destroy_non_wall_blocker(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    script::other_combatants(state, trig, &non_wall(reg))
        .into_iter()
        .map(|creature| Effect::DelayedActionOn {
            source: trig.source,
            affected: creature,
            controller: trig.controller,
            when: DelayedWhen::NextEndOfCombat,
            action: DelayedAction::Destroy,
        })
        .collect()
}

/// "A non-Wall creature."
fn non_wall(reg: &CardRegistry) -> ObjectFilter {
    let wall = reg.interner().lookup("Wall").expect("Wall interned during register()");
    ObjectFilter::creature().without_subtype_sym(wall)
}
