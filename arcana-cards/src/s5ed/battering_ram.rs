// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Battering Ram — `{2}` 1/1 Artifact Creature — Construct.
//! At the beginning of combat on your turn, this creature gains banding
//! until end of combat.
//! Whenever this creature becomes blocked by a Wall, destroy that Wall at
//! end of combat.
//!
//! The Wall's destruction is scheduled for the next end of combat as this
//! creature's own delayed ability about each Wall blocking it
//! (`Effect::DelayedActionOn`, `DelayedAction::Destroy`; CR 603.7e).
//! GAP: blocked by several such creatures, this is one trigger that makes a
//! delayed ability for each, where the rules give one trigger for each
//! (CR 509.3d, A1.5kk).
//! GAP: the kind of creature is read again as the trigger resolves, so one
//! that changed kind in between is left out; the rules read it as blockers
//! are declared (CR 509.3f).

use arcana_core::effects::{DelayedAction, DelayedWhen, Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Battering Ram");
    let construct = reg.interner_mut().intern("Construct");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(construct);
    // Pre-intern the Wall subtype for the blocked-by filter.
    let _wall = reg.interner_mut().intern("Wall");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    let wall_filter = script::subtype_filter(reg, "Wall");
    reg.register(
        CardDefinition::new(name, chars)
            // Begin combat on your turn: gain banding.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::PhaseBegins {
                    phase: Phase::Combat,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: gain_banding,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            // Becomes blocked by a Wall: destroy that Wall.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfBecomesBlockedBy {
                    filter: wall_filter,
                },
                intervening_if: None,
                effect: destroy_blocking_wall,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn gain_banding(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: precise "until end of combat" duration is not expressible;
    // EndOfTurn is the nearest available grant duration.
    vec![Effect::GrantKeyword {
        target: trig.source,
        keyword: KeywordAbility::Banding,
        duration: Duration::EndOfTurn,
    }]
}

/// "Destroy that Wall at end of combat": this creature's delayed ability, one
/// for each Wall blocking it.
fn destroy_blocking_wall(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    script::other_combatants(state, trig, &script::subtype_filter(reg, "Wall"))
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
