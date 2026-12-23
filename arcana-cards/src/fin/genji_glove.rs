// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Genji Glove — `{5}` Artifact — Equipment.
//! "Equipped creature has double strike.
//! Whenever equipped creature attacks, if it's the first combat phase of the
//! turn, untap it. After this phase, there is an additional combat phase.
//! Equip {3}."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Genji Glove");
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
            .with_equip(ManaCost::parse("{3}").expect("valid cost"))
            .with_static(vec![ContinuousEffect::attached_keyword(
                NULL_OBJECT_ID,
                KeywordAbility::DoubleStrike,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::AttachedCreatureDoes {
                    condition: Box::new(TriggerCondition::SelfAttacks),
                },
                intervening_if: Some(is_first_combat_phase),
                effect: untap_and_extra_combat,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn is_first_combat_phase(
    state: &GameState,
    _source: ObjectId,
    _you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    let start = state.turn_event_log_start.min(state.event_log.len());
    let combat_phases = state.event_log[start..]
        .iter()
        .filter(|ev| matches!(ev, GameEvent::PhaseBegins { phase: Phase::Combat }))
        .count();
    state.turn.phase == Phase::Combat && combat_phases <= 1
}

fn untap_and_extra_combat(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(attacker) = trig.attacking_creature() {
        effects.push(Effect::Untap { target: attacker });
    }
    effects.push(Effect::AdditionalCombatPhase);
    effects
}
