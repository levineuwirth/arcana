// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Abomination — `{3}{B}{B}` 2/6 black Horror.
//! "Whenever this creature blocks or becomes blocked by a green or white creature,
//! destroy that creature at end of combat."
//!
//! The trigger is `Custom`: the other creature is green or white as
//! blockers are declared.
//! It schedules the destruction for the next end of combat as this
//! creature's own delayed ability about the other creature
//! (`Effect::DelayedActionOn`, `DelayedAction::Destroy`; CR 603.7e).
//! GAP: blocked by several such creatures, this is one trigger that makes a
//! delayed ability for each, where the rules give one trigger for each
//! (CR 509.3d, A1.5kk).
//! GAP: the kind of creature is read again as the trigger resolves, so one
//! that changed kind in between is left out; the rules read it as blockers
//! are declared (CR 509.3f).

use arcana_core::effects::{DelayedAction, DelayedWhen, Effect};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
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
    let name = reg.interner_mut().intern("Abomination");
    let horror = reg.interner_mut().intern("Horror");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horror);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(6)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(fights_green_or_white),
                intervening_if: None,
                effect: destroy_green_or_white_combatant,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "A green or white creature."
fn green_or_white(state: &GameState, id: ObjectId, source: ObjectId) -> bool {
    [ColorSet::green(), ColorSet::white()].into_iter().any(|color| {
        script::matches_filter(state, id, &ObjectFilter::creature().with_colors(color), source)
    })
}

/// "Whenever this creature blocks or becomes blocked by a green or white
/// creature."
fn fights_green_or_white(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    match event {
        GameEvent::CreatureBlocks { blocker, attacker } => {
            *blocker == source && green_or_white(state, *attacker, source)
        }
        GameEvent::CreatureBlocked { attacker, blockers } => {
            *attacker == source && blockers.iter().any(|b| green_or_white(state, *b, source))
        }
        _ => false,
    }
}

/// "Destroy that creature at end of combat": this creature's delayed ability,
/// one for each creature on the other side that the trigger is about.
fn destroy_green_or_white_combatant(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    script::other_combatants(state, trig, &ObjectFilter::creature())
        .into_iter()
        .filter(|id| green_or_white(state, *id, trig.source))
        .map(|creature| Effect::DelayedActionOn {
            source: trig.source,
            affected: creature,
            controller: trig.controller,
            when: DelayedWhen::NextEndOfCombat,
            action: DelayedAction::Destroy,
        })
        .collect()
}
