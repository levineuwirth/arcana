// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Creepy Puppeteer — `{3}{R}` 4/3 Human Rogue with Haste.
//! "Haste. Whenever this creature attacks, if you attacked with exactly one
//! other creature this combat, you may have that creature's base power and
//! toughness become 4/3 until end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Creepy Puppeteer");
    let human = reg.interner_mut().intern("Human");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Haste],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfAttacks,
            intervening_if: Some(if_attacked_with_exactly_one_other),
            effect: may_set_other_attacker_base_pt,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn other_attackers_this_combat(
    state: &GameState,
    source: ObjectId,
    you: PlayerId,
) -> Vec<ObjectId> {
    if state.active_player() != you {
        return Vec::new();
    }
    let turn_start = state.turn_event_log_start.min(state.event_log.len());
    let combat_start = state.event_log[turn_start..]
        .iter()
        .rposition(|e| {
            matches!(
                e,
                GameEvent::StepBegins {
                    step: Step::DeclareAttackers,
                } | GameEvent::PhaseBegins {
                    phase: Phase::Combat,
                }
            )
        })
        .map(|rel| turn_start + rel + 1)
        .unwrap_or(turn_start);
    state.event_log[combat_start..]
        .iter()
        .filter_map(|e| match e {
            GameEvent::CreatureAttacks { attacker, .. } if *attacker != source => Some(*attacker),
            _ => None,
        })
        .collect()
}

fn if_attacked_with_exactly_one_other(
    state: &GameState,
    source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    other_attackers_this_combat(state, source, you).len() == 1
}

fn may_set_other_attacker_base_pt(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let others = other_attackers_this_combat(state, trig.source, trig.controller);
    if others.len() != 1 {
        return Vec::new();
    }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::SetBasePT {
            target: others[0],
            power: 4,
            toughness: 3,
            duration: Duration::EndOfTurn,
        }),
        otherwise: None,
    }]
}
