// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Command the Stage — `{2}{R}` Sorcery.
//! "Create a 2/2 colorless Wizard Soldier creature token named Cadet, then
//! put a +1/+1 counter on each other Wizard token you control.
//! At the beginning of each upkeep, if an opponent was dealt noncombat
//! damage last turn, return this card from your graveyard to your hand."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PlayerId, PtValue, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Command the Stage");
    let _ = reg.interner_mut().intern("Cadet");
    let _ = reg.interner_mut().intern("Wizard");
    let _ = reg.interner_mut().intern("Soldier");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Create a 2/2 colorless Wizard Soldier creature token named Cadet, then put a +1/+1 counter on each other Wizard token you control.".into(),
                target_requirements: Vec::new(),
                modal: None,
                effect: resolve,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: Some(if_opponent_dealt_noncombat_damage_last_turn),
                effect: return_from_graveyard,
                trigger_zones: vec![Zone::Graveyard(0)],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let cadet = reg.interner().lookup("Cadet").unwrap_or_default();
    let wizard = reg.interner().lookup("Wizard").unwrap_or_default();
    let soldier = reg.interner().lookup("Soldier").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wizard);
    subtypes.0.insert(soldier);

    // Snapshot existing Wizard tokens you control before creating Cadet so
    // only "each other Wizard token you control" receives a counter.
    let other_wizard_filter = script::subtype_filter(reg, "Wizard")
        .tokens_only()
        .controlled_by(ControllerConstraint::You);
    let other_wizards = script::ids_matching(state, &other_wizard_filter, entry.controller);

    let mut effects = vec![Effect::CreateToken {
        controller: entry.controller,
        token: TokenDefinition {
            name: cadet,
            colors: ColorSet::colorless(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            keywords: Vec::new(),
            abilities: Vec::new(),
        },
    }];
    if !other_wizards.is_empty() {
        effects.push(Effect::ForEach {
            targets: other_wizards,
            effect: Box::new(Effect::AddCounters {
                target: NULL_OBJECT_ID,
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            }),
        });
    }
    effects
}

fn if_opponent_dealt_noncombat_damage_last_turn(
    state: &GameState,
    _source: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    let start = state.prev_turn_event_log_start.min(state.event_log.len());
    let end = state.turn_event_log_start.min(state.event_log.len());
    if start >= end {
        return false;
    }
    state.event_log[start..end].iter().any(|ev| {
        matches!(
            ev,
            GameEvent::DamageDealt {
                target: DamageTarget::Player(p),
                amount,
                is_combat: false,
                ..
            } if *p != you && *amount > 0
        )
    })
}

fn return_from_graveyard(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnFromGraveyardToHand {
        target: trig.source,
    }]
}
