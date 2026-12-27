// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Integration tests for Primitive Batch 1 (`a3/primitive-batch-1`):
//! - A1.5cw: Stun counters (CR 122.1d) across untap step, `Effect::Untap`, and Provoke.
//! - A1.5ft: `TriggerFrequency::OncePerTurn` and `OncePerGame` simultaneous-batch guard.
//! - A1.5ec: Synchronous printed replacement statics (`CardDefinition::with_replacement` /
//!   `with_replacements` / `TokenDefinition::with_replacement`), CR 614.12 self-entry
//!   ordering, copy inheritance, ability-loss suppression, and departure cleanup.
//! - Wave 9–11 builder bundle: `Effect::CreateTokenTapped`, `Effect::CreateTokenAndAttach`,
//!   `SourceCondition::Always` + `SelfModification::{CantBeBlocked, MustAttack, DontUntap}`,
//!   and `TargetCount::Between(min, max)`.

use arcana_core::actions::{Action, ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse};
use arcana_core::combat::CombatState;
use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::engine::step;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec, SpellAbilityDef};
use arcana_core::replacement::{
    CounterKindFilter, CounterTarget, ReplacementCondition, ReplacementDuration, ReplacementEffect,
    ReplacementKind,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

fn pass_priority_until_step(
    mut state: GameState,
    registry: &CardRegistry,
    target_turn: u32,
    target_step: Step,
) -> GameState {
    for _ in 0..400 {
        if state.turn.turn_number == target_turn && state.turn.step == target_step {
            return state;
        }
        // Nobody attacks or blocks on the way.
        let nothing = legal_actions(&state, registry).into_iter().find(|a| match a {
            Action::PassPriority => true,
            Action::DeclareAttackers { attackers } => attackers.is_empty(),
            Action::DeclareBlockers { blockers } => blockers.is_empty(),
            _ => false,
        }).expect("a pass, or no attackers or blockers");
        state = step(state, nothing, registry).0;
    }
    panic!(
        "never reached turn {target_turn} {target_step:?}; stuck at turn {} {:?}",
        state.turn.turn_number, state.turn.step
    );
}

fn settle(mut state: GameState, registry: &CardRegistry) -> GameState {
    for _ in 0..200 {
        if state.stack_is_empty()
            && state.pending_choice.is_none()
            && state.pending_trigger_queue.is_empty()
        {
            return state;
        }
        let actions = legal_actions(&state, registry);
        let action = actions
            .iter()
            .find(|a| a.is_pass())
            .or_else(|| actions.iter().find(|a| !a.is_concede()))
            .expect("legal decision")
            .clone();
        state = step(state, action, registry).0;
    }
    panic!("resolution did not settle");
}

fn plain_creature_chars(reg: &mut CardRegistry, name: &str, p: i32, t: i32) -> Characteristics {
    let sym = reg.interner_mut().intern(name);
    Characteristics {
        name: sym,
        mana_cost: Some(ManaCost::parse("{1}").unwrap()),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        ..Default::default()
    }
}

fn put_on_battlefield(
    state: &mut GameState,
    reg: &CardRegistry,
    card_name: &str,
    controller: PlayerId,
) -> ObjectId {
    let cid = reg.card_id_by_name(card_name).expect("registered card");
    let def = reg.get(cid).unwrap();
    let id = state.allocate_object_id();
    let mut obj = GameObject::new(
        id,
        controller,
        Zone::Hand(controller),
        cid,
        def.initial_characteristics().clone(),
    );
    obj.controller = controller;
    state.objects.insert(obj);
    state
        .move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution)
        .expect("entered battlefield")
}

fn put_library_cards(state: &mut GameState, reg: &CardRegistry, card_name: &str, count: usize) {
    let cid = reg.card_id_by_name(card_name).expect("registered card");
    let def = reg.get(cid).unwrap();
    for p in 0..state.num_players() {
        for _ in 0..count {
            let id = state.allocate_object_id();
            let obj = GameObject::new(
                id,
                p,
                Zone::Library(p),
                cid,
                def.initial_characteristics().clone(),
            );
            state.objects.insert(obj);
            state.player_mut(p).library_top_to_bottom.push(id);
        }
    }
}

fn setup_main_phase(reg: &CardRegistry) -> GameState {
    let mut state = GameState::new(2, 42);
    state.turn.turn_number = 1;
    state.turn.active_player = 0;
    state.turn.phase = Phase::PreCombatMain;
    state.turn.step = Step::Main;
    state.priority.give_to(0);
    put_library_cards(&mut state, reg, "Bear", 10);
    state
}

// =============================================================================
// 1. A1.5cw — Stun Counters (CR 122.1d)
// =============================================================================

#[test]
fn a15cw_stun_counters_replace_untap_across_step_effect_and_provoke() {
    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    let sleeper = plain_creature_chars(&mut reg, "Sleeper", 2, 2);
    reg.register(CardDefinition::new(sleeper.name, sleeper).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::DontUntap,
            Duration::WhileSourceOnBattlefield,
        ),
    ]));

    let mut state = setup_main_phase(&reg);

    // --- (a) Untap step with 2 stun counters ---
    let stunned = put_on_battlefield(&mut state, &reg, "Bear", 0);
    state.objects.tap(stunned);
    state.place_counters(CounterTarget::Object(stunned), CounterKind::Stun, 2);

    // Untapped creature with a stun counter must NOT lose it on untap step or Effect::Untap.
    let untapped_with_stun = put_on_battlefield(&mut state, &reg, "Bear", 0);
    state.place_counters(CounterTarget::Object(untapped_with_stun), CounterKind::Stun, 1);

    // Creature that skips untap step must NOT lose a stun counter during untap step.
    let sleeper_id = put_on_battlefield(&mut state, &reg, "Sleeper", 0);
    state.objects.tap(sleeper_id);
    state.place_counters(CounterTarget::Object(sleeper_id), CounterKind::Stun, 1);

    // Advance to player 0's next turn (turn 3): 1st untap attempt removes 1 stun counter.
    let log_before = state.event_log.len();
    state = pass_priority_until_step(state, &reg, 3, Step::Main);
    assert!(
        state.objects.get(stunned).unwrap().is_tapped(),
        "stunned creature stays tapped after 1st untap step"
    );
    assert_eq!(
        state.objects.get(stunned).unwrap().count_counters(CounterKind::Stun),
        1,
        "1st untap step removes exactly 1 stun counter"
    );
    assert!(
        state.event_log[log_before..].iter().any(|e| matches!(
            e,
            GameEvent::CounterRemoved { object_id, kind: CounterKind::Stun, count: 1 }
                if *object_id == stunned
        )),
        "replacing untap emits CounterRemoved for the stun counter"
    );
    assert!(
        !state.event_log[log_before..].iter().any(|e| matches!(
            e,
            GameEvent::Untapped { object_id } if *object_id == stunned
        )),
        "replacing untap must not emit GameEvent::Untapped"
    );
    assert_eq!(
        state
            .objects
            .get(untapped_with_stun)
            .unwrap()
            .count_counters(CounterKind::Stun),
        1,
        "untapped permanent does not lose its stun counter during untap step"
    );
    assert_eq!(
        state.objects.get(sleeper_id).unwrap().count_counters(CounterKind::Stun),
        1,
        "permanent that skips untap step does not lose its stun counter during untap step"
    );

    // Turn 5: 2nd untap attempt removes the 2nd stun counter; still tapped.
    state = pass_priority_until_step(state, &reg, 5, Step::Main);
    assert!(state.objects.get(stunned).unwrap().is_tapped());
    assert_eq!(
        state.objects.get(stunned).unwrap().count_counters(CounterKind::Stun),
        0
    );

    // Turn 7: 3rd untap attempt actually untaps it and emits Untapped.
    let log_before_untap = state.event_log.len();
    state = pass_priority_until_step(state, &reg, 7, Step::Main);
    assert!(!state.objects.get(stunned).unwrap().is_tapped());
    assert!(state.event_log[log_before_untap..].iter().any(|e| matches!(
        e,
        GameEvent::Untapped { object_id } if *object_id == stunned
    )));

    // --- (b) Effect::Untap on tapped vs untapped permanent with stun counter ---
    Effect::Untap { target: untapped_with_stun }.execute(&mut state);
    assert_eq!(
        state
            .objects
            .get(untapped_with_stun)
            .unwrap()
            .count_counters(CounterKind::Stun),
        1,
        "Effect::Untap on an already-untapped permanent must not remove its stun counter"
    );

    state.objects.tap(untapped_with_stun);
    let log_eff = state.event_log.len();
    Effect::Untap { target: untapped_with_stun }.execute(&mut state);
    assert!(
        state.objects.get(untapped_with_stun).unwrap().is_tapped(),
        "Effect::Untap replaces untap with removing stun counter"
    );
    assert_eq!(
        state
            .objects
            .get(untapped_with_stun)
            .unwrap()
            .count_counters(CounterKind::Stun),
        0
    );
    assert!(!state.event_log[log_eff..].iter().any(|e| matches!(
        e,
        GameEvent::Untapped { object_id } if *object_id == untapped_with_stun
    )));

    Effect::Untap { target: untapped_with_stun }.execute(&mut state);
    assert!(
        !state.objects.get(untapped_with_stun).unwrap().is_tapped(),
        "second Effect::Untap untaps once stun counters are gone"
    );

    // --- (c) ChoiceFollowUp::Provoke honors stun counters and emits Untapped when unstunned ---
    let provoker = put_on_battlefield(&mut state, &reg, "Bear", 0);
    let defender_stunned = put_on_battlefield(&mut state, &reg, "Bear", 1);
    let defender_clear = put_on_battlefield(&mut state, &reg, "Bear", 1);
    state.objects.tap(defender_stunned);
    state.objects.tap(defender_clear);
    state.place_counters(CounterTarget::Object(defender_stunned), CounterKind::Stun, 1);

    state.combat = Some(CombatState::new());
    state.pending_choice_follow_up = Some(ChoiceFollowUp::Provoke { provoker });
    let cid1 = state.push_pending_choice(
        0,
        ChoiceContext::ResolvingStack(0),
        ChoiceKind::PickCards {
            candidates: vec![defender_stunned],
            min: 0,
            max: 1,
        },
    );
    state = step(
        state,
        Action::SubmitResolutionChoice {
            id: cid1,
            response: ChoiceResponse::PickCards {
                picked: vec![defender_stunned],
            },
        },
        &reg,
    )
    .0;
    assert!(
        state.objects.get(defender_stunned).unwrap().is_tapped(),
        "Provoke untap is replaced by removing a stun counter"
    );
    assert_eq!(
        state
            .objects
            .get(defender_stunned)
            .unwrap()
            .count_counters(CounterKind::Stun),
        0
    );
    assert!(
        state
            .combat
            .as_ref()
            .unwrap()
            .must_block
            .contains(&(defender_stunned, provoker)),
        "must_block still applies even when stun counter replaced the untap"
    );

    let log_provoke = state.event_log.len();
    state.pending_choice_follow_up = Some(ChoiceFollowUp::Provoke { provoker });
    let cid2 = state.push_pending_choice(
        0,
        ChoiceContext::ResolvingStack(0),
        ChoiceKind::PickCards {
            candidates: vec![defender_clear],
            min: 0,
            max: 1,
        },
    );
    state = step(
        state,
        Action::SubmitResolutionChoice {
            id: cid2,
            response: ChoiceResponse::PickCards {
                picked: vec![defender_clear],
            },
        },
        &reg,
    )
    .0;
    assert!(
        !state.objects.get(defender_clear).unwrap().is_tapped(),
        "unstunned defender untaps on Provoke"
    );
    assert!(
        state.event_log[log_provoke..].iter().any(|e| matches!(
            e,
            GameEvent::Untapped { object_id } if *object_id == defender_clear
        )),
        "Provoke untap emits GameEvent::Untapped when not replaced"
    );
}

// =============================================================================
// 2. A1.5ft — OncePerTurn / OncePerGame Simultaneous-Batch Guard
// =============================================================================

fn gain_2_life(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::GainLife { player: trig.controller, amount: 2 }]
}

fn gain_3_life(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::GainLife { player: trig.controller, amount: 3 }]
}

fn wrath_other_creatures(
    state: &GameState,
    _entry: &arcana_core::stack::StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // Destroy every creature with power == 2 (leaves the 1/1 watcher alive).
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| {
            o.is_creature()
                && o.characteristics.power == Some(PtValue::Fixed(2))
        })
        .map(|o| Effect::DestroyPermanent { target: o.id })
        .collect()
}

#[test]
fn a15ft_once_per_turn_and_once_per_game_fire_once_per_simultaneous_batch() {
    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    let watcher_chars = plain_creature_chars(&mut reg, "Batch Watcher", 1, 1);
    let watcher_def = CardDefinition::new(watcher_chars.name, watcher_chars)
        .with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::ZoneChange {
                filter: ObjectFilter::creature(),
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            },
            intervening_if: None,
            effect: gain_2_life,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::OncePerTurn,
            target_requirements: Vec::new(),
        })
        .with_triggered_ability(TriggeredAbilityDef {
            id: 2,
            trigger_condition: TriggerCondition::ZoneChange {
                filter: ObjectFilter::creature(),
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            },
            intervening_if: None,
            effect: gain_3_life,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::OncePerGame,
            target_requirements: Vec::new(),
        });
    reg.register(watcher_def);

    let sweep_name = reg.interner_mut().intern("Mini Sweep");
    let sweep_chars = Characteristics {
        name: sweep_name,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(sweep_name, sweep_chars).with_spell_ability(
        SpellAbilityDef {
            text: "Destroy all 2-power creatures.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: wrath_other_creatures,
        },
    ));

    let mut state = setup_main_phase(&reg);
    let _watcher = put_on_battlefield(&mut state, &reg, "Batch Watcher", 0);
    for _ in 0..3 {
        put_on_battlefield(&mut state, &reg, "Bear", 1);
    }

    // Cast Mini Sweep to kill 3 Bears simultaneously in one resolution batch.
    let sweep_cid = reg.card_id_by_name("Mini Sweep").unwrap();
    let sweep_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        sweep_id,
        0,
        Zone::Hand(0),
        sweep_cid,
        reg.get(sweep_cid).unwrap().initial_characteristics().clone(),
    ));
    let cast = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sweep_id))
        .expect("castable Mini Sweep");
    state = step(state, cast, &reg).0;
    state = settle(state, &reg);

    // Both OncePerTurn (+2) and OncePerGame (+3) must fire ONCE each -> 20 + 5 = 25 (NOT 20 + 15).
    assert_eq!(
        state.player(0).life,
        25,
        "3 simultaneous deaths must fire OncePerTurn once (+2) and OncePerGame once (+3)"
    );

    // Advance to turn 2, put 2 more Bears out, and sweep again.
    state = pass_priority_until_step(state, &reg, 2, Step::Main);
    for _ in 0..2 {
        put_on_battlefield(&mut state, &reg, "Bear", 1);
    }
    let sweep2 = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        sweep2,
        1,
        Zone::Hand(1),
        sweep_cid,
        reg.get(sweep_cid).unwrap().initial_characteristics().clone(),
    ));
    let cast2 = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sweep2))
        .expect("castable Mini Sweep 2");
    state = step(state, cast2, &reg).0;
    state = settle(state, &reg);

    // Turn 2: OncePerTurn resets and fires ONCE (+2 -> 27); OncePerGame stays spent (+0).
    assert_eq!(
        state.player(0).life,
        27,
        "on next turn OncePerTurn fires once (+2) while OncePerGame stays exhausted"
    );
}

// =============================================================================
// 3. A1.5ec — Synchronous Printed Replacement Statics
// =============================================================================

#[test]
fn a15ec_printed_replacement_synchronous_cr614_12_copy_ability_loss_and_cleanup() {
    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    // Hardened Scales-style enchantment using `.with_replacement(...)` (NO ETB trigger).
    let scales_name = reg.interner_mut().intern("Printed Scales");
    let scales_chars = Characteristics {
        name: scales_name,
        mana_cost: Some(ManaCost::parse("{G}").unwrap()),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(scales_name, scales_chars).with_replacement(
        ReplacementEffect {
            source: NULL_OBJECT_ID,
            id: 0,
            condition: ReplacementCondition::WouldPlaceCounters {
                object_filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                kinds: CounterKindFilter::Only(CounterKind::PlusOnePlusOne),
            },
            kind: ReplacementKind::AddAdditionalCounters(1),
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        },
    ));

    // Creature with BOTH enters-with 1 counter AND printed Scales replacement:
    // CR 614.12 says its own general replacement must NOT modify its own entry.
    let self_scales_chars = plain_creature_chars(&mut reg, "Self Scales Creature", 1, 1);
    reg.register(
        CardDefinition::new(self_scales_chars.name, self_scales_chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            })
            .with_replacement(ReplacementEffect {
                source: NULL_OBJECT_ID,
                id: 0,
                condition: ReplacementCondition::WouldPlaceCounters {
                    object_filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                    kinds: CounterKindFilter::Only(CounterKind::PlusOnePlusOne),
                },
                kind: ReplacementKind::AddAdditionalCounters(1),
                is_self_replacement: false,
                duration: ReplacementDuration::WhileSourceOnBattlefield,
                state_gate: None,
            }),
    );

    let mut state = setup_main_phase(&reg);
    let bear_id = put_on_battlefield(&mut state, &reg, "Bear", 0);

    // Put Printed Scales on the battlefield: active IMMEDIATELY with zero triggers on stack.
    let scales_id = put_on_battlefield(&mut state, &reg, "Printed Scales", 0);
    assert!(state.stack.is_empty(), "printed replacement uses no ETB trigger");
    assert!(state.pending_trigger_queue.is_empty());

    // Calling install_printed_replacements again is idempotent (no duplicate).
    state.install_printed_replacements(scales_id);

    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state
            .objects
            .get(bear_id)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        2,
        "printed replacement applies synchronously (+1 -> 2 counters)"
    );

    // Copy inherits the printed replacement (CR 707.2).
    state.currently_resolving_controller = Some(0);
    Effect::CopyPermanent { target: scales_id }.execute(&mut state);
    state.currently_resolving_controller = None;
    let copy_id = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token && o.characteristics.name == scales_name)
        .expect("token copy created")
        .id;

    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state
            .objects
            .get(bear_id)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        5, // 2 + (1 + 1 + 1)
        "both original and token copy add +1 counter"
    );

    // Ability loss suppresses the original's printed replacement while leaving the copy active.
    Effect::LoseAllAbilities {
        target: scales_id,
        duration: Duration::EndOfTurn,
    }
    .execute(&mut state);
    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state
            .objects
            .get(bear_id)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        7, // 5 + (1 + 1 from copy alone)
        "LoseAllAbilities suppresses the affected permanent's printed replacement"
    );

    // Departure cleans up printed replacements.
    state.move_object_to_zone(scales_id, Zone::Graveyard(0), MoveCause::SpellResolution);
    state.move_object_to_zone(copy_id, Zone::Graveyard(0), MoveCause::SpellResolution);
    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state
            .objects
            .get(bear_id)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        8, // 7 + 1 (no replacements active)
        "printed replacements expire when their sources leave the battlefield"
    );

    // CR 614.12: cast Self Scales Creature; its own general replacement must NOT
    // add to its own enters-with counters, and must apply immediately afterward.
    let self_scales_cid = reg.card_id_by_name("Self Scales Creature").unwrap();
    let cast_card = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        cast_card,
        0,
        Zone::Hand(0),
        self_scales_cid,
        reg.get(self_scales_cid).unwrap().initial_characteristics().clone(),
    ));
    state.player_mut(0).mana_pool.add_mana(ManaColor::Colorless, 1, 0);
    let cast = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == cast_card))
        .expect("castable Self Scales Creature");
    state = step(state, cast, &reg).0;
    state = settle(state, &reg);

    let self_scales_bf = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == self_scales_cid)
        .expect("Self Scales Creature on battlefield")
        .id;
    assert_eq!(
        state
            .objects
            .get(self_scales_bf)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        1,
        "CR 614.12: permanent's own general replacement does not add to its own enters-with counters"
    );
    state.place_counters(
        CounterTarget::Object(self_scales_bf),
        CounterKind::PlusOnePlusOne,
        1,
    );
    assert_eq!(
        state
            .objects
            .get(self_scales_bf)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        3, // 1 + (1 + 1)
        "printed replacement is live immediately after entry finishes"
    );
}

fn dig_two_creatures(
    _state: &GameState,
    entry: &arcana_core::stack::StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DigTopNTo {
        player: entry.controller,
        count: 2,
        filter: Some(ObjectFilter::creature()),
        min: 2,
        max: 2,
        dest: arcana_core::effects::DigDest::Battlefield,
        rest: arcana_core::effects::DigRest::BottomRandom,
    }]
}

#[test]
fn a15ec_batch_entry_is_order_independent_and_token_doubler_does_not_double_self() {
    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    let dig_name = reg.interner_mut().intern("Mini CoCo");
    let dig_chars = Characteristics {
        name: dig_name,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    let dig_cid = reg.register(
        CardDefinition::new(dig_name, dig_chars).with_spell_ability(SpellAbilityDef {
            text: "Put top 2 creatures onto the battlefield.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: dig_two_creatures,
        }),
    );

    // Permanent with "Creatures enter tapped" printed replacement.
    let orb_chars = plain_creature_chars(&mut reg, "Tap Orb", 1, 1);
    reg.register(CardDefinition::new(orb_chars.name, orb_chars).with_replacement(
        ReplacementEffect {
            source: NULL_OBJECT_ID,
            id: 0,
            condition: ReplacementCondition::WouldEnterBattlefield {
                object_filter: ObjectFilter::creature(),
            },
            kind: ReplacementKind::EtbTapped,
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        },
    ));

    // (a) Simultaneous batch entry (e.g. Collected Company / DigTopNTo::Battlefield):
    // neither order lets Tap Orb tap the co-entering Bear (CR 614.12), while a
    // Bear entering *after* the batch DOES enter tapped.
    for orb_first in [true, false] {
        let mut state = setup_main_phase(&reg);
        let orb_cid = reg.card_id_by_name("Tap Orb").unwrap();
        let bear_cid = reg.card_id_by_name("Bear").unwrap();
        let orb_lib = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            orb_lib,
            0,
            Zone::Library(0),
            orb_cid,
            reg.get(orb_cid).unwrap().initial_characteristics().clone(),
        ));
        let bear_lib = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            bear_lib,
            0,
            Zone::Library(0),
            bear_cid,
            reg.get(bear_cid).unwrap().initial_characteristics().clone(),
        ));
        let lib = &mut state.player_mut(0).library_top_to_bottom;
        lib.clear();
        if orb_first {
            lib.push(orb_lib);
            lib.push(bear_lib);
        } else {
            lib.push(bear_lib);
            lib.push(orb_lib);
        }

        let spell_id = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            spell_id,
            0,
            Zone::Hand(0),
            dig_cid,
            reg.get(dig_cid).unwrap().initial_characteristics().clone(),
        ));
        let cast = legal_actions(&state, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_id))
            .expect("castable Mini CoCo");
        state = step(state, cast, &reg).0;
        // Pass priority to resolve Mini CoCo, then answer the PickCards prompt
        // in the exact `orb_first` order so both batch orders are exercised.
        while state.pending_choice.is_none() && !state.stack_is_empty() {
            state = step(state, Action::PassPriority, &reg).0;
        }
        if let Some(choice) = state.pending_choice.clone() {
            let picked = if orb_first {
                vec![orb_lib, bear_lib]
            } else {
                vec![bear_lib, orb_lib]
            };
            state = step(
                state,
                Action::SubmitResolutionChoice {
                    id: choice.id,
                    response: ChoiceResponse::PickCards { picked },
                },
                &reg,
            )
            .0;
        }
        state = settle(state, &reg);

        let bf_orb = state
            .objects
            .objects_in_zone(Zone::Battlefield)
            .find(|o| o.card_id == orb_cid)
            .expect("orb entered");
        let bf_bear = state
            .objects
            .objects_in_zone(Zone::Battlefield)
            .find(|o| o.card_id == bear_cid)
            .expect("bear entered");
        assert!(
            !bf_orb.is_tapped() && !bf_bear.is_tapped(),
            "CR 614.12 (orb_first={orb_first}): co-entering permanents must both enter untapped"
        );

        // Once the batch has landed, Tap Orb's replacement IS active for later entries.
        let later_bear = put_on_battlefield(&mut state, &reg, "Bear", 0);
        assert!(
            state.objects.get(later_bear).unwrap().is_tapped(),
            "orb_first={orb_first}: Tap Orb taps creatures entering after the batch"
        );
    }

    // (b) A token carrying its own printed token-doubling replacement must NOT
    // double its own creation event (CR 614.12), then DOES double a later token.
    let mut state = setup_main_phase(&reg);
    let doubler_tok = TokenDefinition {
        name: reg.interner_mut().intern("Self Doubler"),
        colors: ColorSet::new(),
        types: TypeLine::CREATURE.into(),
        subtypes: SubtypeSet::default(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: Vec::new(),
        abilities: Vec::new(),
    }
    .with_replacement(ReplacementEffect {
        source: NULL_OBJECT_ID,
        id: 0,
        condition: ReplacementCondition::WouldCreateToken {
            token_filter: ObjectFilter::default().controlled_by(ControllerConstraint::You),
        },
        kind: ReplacementKind::MultiplyTokens(2),
        is_self_replacement: false,
        duration: ReplacementDuration::WhileSourceOnBattlefield,
        state_gate: None,
    });
    Effect::CreateToken {
        controller: 0,
        token: doubler_tok.clone(),
    }
    .execute(&mut state);
    assert_eq!(
        state
            .objects
            .objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token)
            .count(),
        1,
        "token with printed token doubler must not double its own creation"
    );

    // A second CreateToken IS doubled by the first token now on the battlefield (1 + 2 = 3).
    Effect::CreateToken {
        controller: 0,
        token: doubler_tok,
    }
    .execute(&mut state);
    assert_eq!(
        state
            .objects
            .objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token)
            .count(),
        3,
        "existing token doubler doubles subsequent tokens (without new tokens doubling themselves)"
    );
}

#[test]
fn a15ec_printed_replacement_respects_dfc_transform_and_face_gate() {
    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    let front_chars = plain_creature_chars(&mut reg, "Front Doubler", 2, 2);
    let back_chars = plain_creature_chars(&mut reg, "Back Plain", 3, 3);
    // Front face doubles life gain (`WhileSourceOnBattlefield`); back face
    // adds +1 to +1/+1 counters (`WhileSourceShowsFace(1)`).
    let dfc = CardDefinition::new(front_chars.name, front_chars)
        .with_transform_back(arcana_core::registry::CardFace {
            name: back_chars.name,
            characteristics: back_chars,
            spell_ability: None,
        })
        .with_replacement(ReplacementEffect {
            source: NULL_OBJECT_ID,
            id: 0,
            condition: ReplacementCondition::WouldGainLife {
                player: ControllerConstraint::You,
            },
            kind: ReplacementKind::MultiplyLifeGain(2),
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        })
        .with_replacement(ReplacementEffect {
            source: NULL_OBJECT_ID,
            id: 0,
            condition: ReplacementCondition::WouldPlaceCounters {
                object_filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                kinds: CounterKindFilter::Only(CounterKind::PlusOnePlusOne),
            },
            kind: ReplacementKind::AddAdditionalCounters(1),
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceShowsFace(1),
            state_gate: None,
        });
    let dfc_cid = reg.register(dfc);

    let mut state = setup_main_phase(&reg);
    let bear_id = put_on_battlefield(&mut state, &reg, "Bear", 0);

    // Instantiate via engine helper so `back_face_characteristics` is populated.
    let hand_id = state.allocate_object_id();
    state.objects.insert(arcana_core::engine::instantiate_card_object(
        &reg,
        hand_id,
        0,
        Zone::Hand(0),
        dfc_cid,
    ));
    let id = state
        .move_object_to_zone(hand_id, Zone::Battlefield, MoveCause::SpellResolution)
        .expect("DFC entered front-face up");

    // Front face (face 0): life gain doubled (+2), counter bonus INACTIVE (+1).
    Effect::GainLife { player: 0, amount: 1 }.execute(&mut state);
    assert_eq!(state.player(0).life, 22, "front face doubles life gain");
    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state.objects.get(bear_id).unwrap().count_counters(CounterKind::PlusOnePlusOne),
        1,
        "back-face WhileSourceShowsFace(1) replacement is inactive on front face"
    );

    // Transform to back face (face 1): front life-gain doubler STOPS (+1), back counter bonus ACTIVATES (+2).
    Effect::Transform { target: id }.execute(&mut state);
    assert_eq!(state.objects.get(id).unwrap().visible_face, 1);
    Effect::GainLife { player: 0, amount: 1 }.execute(&mut state);
    assert_eq!(state.player(0).life, 23, "front-face replacement stops after transforming");
    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state.objects.get(bear_id).unwrap().count_counters(CounterKind::PlusOnePlusOne),
        3, // 1 + (1 + 1)
        "back-face WhileSourceShowsFace(1) replacement activates on back face"
    );

    // Transform back to front face (face 0): front resumes (+2), back stops (+1).
    Effect::Transform { target: id }.execute(&mut state);
    assert_eq!(state.objects.get(id).unwrap().visible_face, 0);
    Effect::GainLife { player: 0, amount: 1 }.execute(&mut state);
    assert_eq!(state.player(0).life, 25, "front-face replacement resumes on transforming back");
    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state.objects.get(bear_id).unwrap().count_counters(CounterKind::PlusOnePlusOne),
        4, // 3 + 1
        "back-face replacement deactivates when transformed back to front"
    );

    // Clean up and enter directly transformed (back face up) from graveyard:
    // front replacement must NOT apply; back `WhileSourceShowsFace(1)` MUST apply immediately.
    state.move_object_to_zone(id, Zone::Graveyard(0), MoveCause::SpellResolution);
    let gy_id = state
        .objects
        .objects_in_zone(Zone::Graveyard(0))
        .find(|o| o.card_id == dfc_cid)
        .unwrap()
        .id;
    Effect::ReturnFromGraveyardAs {
        target: gy_id,
        controller: Some(0),
        tapped: false,
        transformed: true,
        counters: Vec::new(),
        becomes: Vec::new(),
    }
    .execute(&mut state);
    let bf_back = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == dfc_cid)
        .unwrap()
        .id;
    assert_eq!(state.objects.get(bf_back).unwrap().visible_face, 1);
    Effect::GainLife { player: 0, amount: 1 }.execute(&mut state);
    assert_eq!(
        state.player(0).life,
        26,
        "entering back-face up does not activate front-face replacement"
    );
    state.place_counters(CounterTarget::Object(bear_id), CounterKind::PlusOnePlusOne, 1);
    assert_eq!(
        state.objects.get(bear_id).unwrap().count_counters(CounterKind::PlusOnePlusOne),
        6, // 4 + (1 + 1)
        "entering back-face up activates back-face WhileSourceShowsFace(1) replacement"
    );
}

// =============================================================================
// 4. Builders: CreateTokenTapped & CreateTokenAndAttach
// =============================================================================

#[test]
fn builder_create_token_tapped_and_create_token_and_attach() {
    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    // Token doubler using `.with_replacement(...)`.
    let doubler_name = reg.interner_mut().intern("Token Doubler");
    let doubler_chars = Characteristics {
        name: doubler_name,
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(doubler_name, doubler_chars).with_replacement(
        ReplacementEffect {
            source: NULL_OBJECT_ID,
            id: 0,
            condition: ReplacementCondition::WouldCreateToken {
                token_filter: ObjectFilter::default().controlled_by(ControllerConstraint::You),
            },
            kind: ReplacementKind::MultiplyTokens(2),
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        },
    ));

    // Equipment with +2/+1 static.
    let equip_name = reg.interner_mut().intern("Job Sword");
    let equip_sub = reg.interner_mut().intern("Equipment");
    let mut equip_subs = SubtypeSet::default();
    equip_subs.insert(equip_sub);
    let equip_chars = Characteristics {
        name: equip_name,
        types: TypeLine::ARTIFACT.into(),
        subtypes: equip_subs,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(equip_name, equip_chars)
            .with_equip(ManaCost::parse("{2}").unwrap())
            .with_static(vec![ContinuousEffect::attached_pt(
                NULL_OBJECT_ID,
                2,
                1,
                Duration::WhileSourceOnBattlefield,
            )]),
    );

    let hero_name = reg.interner_mut().intern("Hero");
    let mut hero_subs = SubtypeSet::default();
    hero_subs.insert(hero_name);
    let hero_token = TokenDefinition {
        name: hero_name,
        colors: ColorSet::new(),
        types: TypeLine::CREATURE.into(),
        subtypes: hero_subs,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: Vec::new(),
        abilities: Vec::new(),
    };

    let mut state = setup_main_phase(&reg);

    // --- (a) CreateTokenTapped without and with doubler ---
    let log_before = state.event_log.len();
    Effect::CreateTokenTapped {
        controller: 0,
        token: hero_token.clone(),
    }
    .execute(&mut state);
    let tapped_toks: Vec<ObjectId> = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token)
        .map(|o| o.id)
        .collect();
    assert_eq!(tapped_toks.len(), 1);
    assert!(
        state.objects.get(tapped_toks[0]).unwrap().is_tapped(),
        "CreateTokenTapped creates a tapped token"
    );
    assert!(
        !state.event_log[log_before..]
            .iter()
            .any(|e| matches!(e, GameEvent::Tapped { .. })),
        "entering tapped must not emit GameEvent::Tapped"
    );

    // With doubler: both created tokens enter tapped.
    let doubler_id = put_on_battlefield(&mut state, &reg, "Token Doubler", 0);
    Effect::CreateTokenTapped {
        controller: 0,
        token: hero_token.clone(),
    }
    .execute(&mut state);
    let all_toks: Vec<&GameObject> = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token)
        .collect();
    assert_eq!(all_toks.len(), 3, "1 prior + 2 doubled tokens");
    assert!(
        all_toks.iter().all(|o| o.is_tapped()),
        "every multiplied CreateTokenTapped token enters tapped"
    );

    // --- (b) CreateTokenAndAttach (with doubler, then without attachment on board) ---
    let equip_id = put_on_battlefield(&mut state, &reg, "Job Sword", 0);
    Effect::CreateTokenAndAttach {
        controller: 0,
        token: hero_token.clone(),
        attachment: equip_id,
    }
    .execute(&mut state);

    let attached_host = state
        .objects
        .get(equip_id)
        .unwrap()
        .attached_to
        .expect("Equipment attached to created token");
    assert!(state.objects.get(attached_host).unwrap().is_token);
    assert!(!state.objects.get(attached_host).unwrap().is_tapped());
    assert_eq!(state.computed_power(attached_host), Some(3));
    assert_eq!(state.computed_toughness(attached_host), Some(2));
    // Doubler created 2 Hero tokens (total 5 tokens now), only 1 has the Equipment.
    let tok_count = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token)
        .count();
    assert_eq!(tok_count, 5);

    // If attachment left the battlefield before resolution, token is still created without panic.
    state.move_object_to_zone(doubler_id, Zone::Graveyard(0), MoveCause::SpellResolution);
    state.move_object_to_zone(equip_id, Zone::Graveyard(0), MoveCause::SpellResolution);
    Effect::CreateTokenAndAttach {
        controller: 0,
        token: hero_token,
        attachment: equip_id,
    }
    .execute(&mut state);
    let tok_count_after = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token)
        .count();
    assert_eq!(
        tok_count_after, 6,
        "token is still created even when attachment left the battlefield"
    );
}

// =============================================================================
// 5. Builders: SourceCondition::Always + SelfModification::{CantBeBlocked, MustAttack, DontUntap}
// =============================================================================

#[test]
fn builder_self_modification_always_and_conditional_combat_and_untap_statics() {
    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    let relic_name = reg.interner_mut().intern("Relic");
    let relic_chars = Characteristics {
        name: relic_name,
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(relic_name, relic_chars));

    // Unconditional static: can't be blocked + must attack + doesn't untap.
    let ghost = plain_creature_chars(&mut reg, "Always Static Creature", 3, 3);
    reg.register(CardDefinition::new(ghost.name, ghost).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::CantBeBlocked,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::MustAttack,
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::Always,
            SelfModification::DontUntap,
            Duration::WhileSourceOnBattlefield,
        ),
    ]));

    // Conditional static: can't be blocked as long as you control an artifact.
    let metal_sneak = plain_creature_chars(&mut reg, "Artifact Sneak", 2, 2);
    reg.register(CardDefinition::new(metal_sneak.name, metal_sneak).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            SourceCondition::ControllerControlsAtLeast {
                filter: ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
                min: 1,
            },
            SelfModification::CantBeBlocked,
            Duration::WhileSourceOnBattlefield,
        ),
    ]));

    let mut state = setup_main_phase(&reg);
    let plain_id = put_on_battlefield(&mut state, &reg, "Bear", 0);
    let always_id = put_on_battlefield(&mut state, &reg, "Always Static Creature", 0);
    let cond_id = put_on_battlefield(&mut state, &reg, "Artifact Sneak", 0);

    // Unconditional statics active immediately on entry with zero triggers.
    assert!(state.stack.is_empty());
    assert!(state.cant_be_blocked(always_id));
    assert!(state.must_attack(always_id));
    assert!(state.skips_untap(always_id));
    assert!(!state.cant_be_blocked(plain_id));
    assert!(!state.must_attack(plain_id));
    assert!(!state.skips_untap(plain_id));

    // Conditional static toggles live with artifact presence.
    assert!(!state.cant_be_blocked(cond_id));
    let relic_id = put_on_battlefield(&mut state, &reg, "Relic", 0);
    assert!(state.cant_be_blocked(cond_id));
    state.move_object_to_zone(relic_id, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert!(!state.cant_be_blocked(cond_id));

    // Tap both always_id and plain_id; on next turn plain_id untaps and always_id stays tapped.
    state.objects.tap(plain_id);
    state.objects.tap(always_id);
    state = pass_priority_until_step(state, &reg, 3, Step::Main);
    assert!(!state.objects.get(plain_id).unwrap().is_tapped());
    assert!(
        state.objects.get(always_id).unwrap().is_tapped(),
        "SelfModification::DontUntap keeps permanent tapped across untap step"
    );

    // Ability loss suppresses printed self-statics (CR 613.6).
    Effect::LoseAllAbilities {
        target: always_id,
        duration: Duration::EndOfTurn,
    }
    .execute(&mut state);
    assert!(!state.cant_be_blocked(always_id));
    assert!(!state.must_attack(always_id));
    assert!(!state.skips_untap(always_id));
}

// =============================================================================
// 6. Builder: TargetCount::Between(min, max)
// =============================================================================

fn noop_spell(
    _state: &GameState,
    _entry: &arcana_core::stack::StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

#[test]
fn builder_target_count_between_validates_and_enumerates_bounds() {
    assert!(!TargetCount::Between(1, 2).is_valid_count(0, None));
    assert!(TargetCount::Between(1, 2).is_valid_count(1, None));
    assert!(TargetCount::Between(1, 2).is_valid_count(2, None));
    assert!(!TargetCount::Between(1, 2).is_valid_count(3, None));
    assert!(!TargetCount::Between(3, 1).is_valid_count(2, None));

    let mut reg = CardRegistry::new();
    let bear = plain_creature_chars(&mut reg, "Bear", 2, 2);
    reg.register(CardDefinition::new(bear.name, bear));

    let charm_name = reg.interner_mut().intern("One Or Two Spell");
    let charm_chars = Characteristics {
        name: charm_name,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(charm_name, charm_chars).with_spell_ability(
        SpellAbilityDef {
            text: "Choose one or two target creatures.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Between(1, 2),
                controller: None,
            }],
            modal: None,
            effect: noop_spell,
        },
    ));

    let mut state = setup_main_phase(&reg);
    let spell_cid = reg.card_id_by_name("One Or Two Spell").unwrap();
    let spell_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        spell_id,
        0,
        Zone::Hand(0),
        spell_cid,
        reg.get(spell_cid).unwrap().initial_characteristics().clone(),
    ));

    // 0 creatures -> uncastable (requires at least 1).
    let casts_0: Vec<_> = legal_actions(&state, &reg)
        .into_iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_id))
        .collect();
    assert!(
        casts_0.is_empty(),
        "Between(1, 2) must not be castable with 0 legal targets"
    );

    // 1 creature -> exactly 1 cast action with 1 target.
    let c1 = put_on_battlefield(&mut state, &reg, "Bear", 1);
    let casts_1: Vec<_> = legal_actions(&state, &reg)
        .into_iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_id))
        .collect();
    assert_eq!(casts_1.len(), 1);
    if let Action::CastSpell { targets, .. } = &casts_1[0] {
        assert_eq!(targets.len(), 1);
        assert_eq!(targets.targets[0].object_id(), Some(c1));
    }

    // 3 creatures -> C(3, 1) + C(3, 2) = 6 selections (all size 1 or 2, distinct targets).
    let _c2 = put_on_battlefield(&mut state, &reg, "Bear", 1);
    let _c3 = put_on_battlefield(&mut state, &reg, "Bear", 1);
    let casts_3: Vec<_> = legal_actions(&state, &reg)
        .into_iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_id))
        .collect();
    assert_eq!(
        casts_3.len(),
        6,
        "Between(1, 2) over 3 creatures enumerates 3 single-target + 3 two-target casts"
    );
    let mut ones = 0;
    let mut twos = 0;
    for a in &casts_3 {
        if let Action::CastSpell { targets, .. } = a {
            match targets.len() {
                1 => ones += 1,
                2 => {
                    assert_ne!(
                        targets.targets[0], targets.targets[1],
                        "CR 115.3: multi-target selection must pick distinct targets"
                    );
                    twos += 1;
                }
                other => panic!("unexpected target count {other} for Between(1, 2)"),
            }
        }
    }
    assert_eq!((ones, twos), (3, 3));
}


/// A1.5ji: `becomes` on a return is run on the permanent the card becomes.
/// The placeholder takes the new id, as an effect's target and as a
/// continuous effect's source and target; a real id is left alone; and an
/// effect bound to the permanent leaves with it.
#[test]
fn a_return_carries_what_the_permanent_becomes() {
    use arcana_core::effects::KeywordAbility;
    use arcana_core::state::GameState;
    use arcana_core::types::{PtValue, SubtypeSet, TypeLine};
    let mut reg = CardRegistry::new();
    let name = reg.interner_mut().intern("Returned Bear");
    let angel = reg.interner_mut().intern("Angel");
    let cid = reg.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    }));
    let mut state = GameState::new(2, 0);
    let add = |state: &mut GameState, zone: Zone| {
        let id = state.allocate_object_id();
        let chars = reg.get(cid).unwrap().initial_characteristics().clone();
        state.objects.insert(GameObject::new(id, 0, zone, cid, chars));
        id
    };
    let other = add(&mut state, Zone::Battlefield);
    let card = add(&mut state, Zone::Graveyard(0));
    let mut subs = SubtypeSet::default();
    subs.0.insert(angel);
    Effect::ReturnFromGraveyardAs {
        target: card,
        controller: None,
        tapped: false,
        transformed: false,
        counters: Vec::new(),
        becomes: vec![
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::add_subtypes(
                    NULL_OBJECT_ID, NULL_OBJECT_ID, subs, Duration::WhileSourceOnBattlefield),
            },
            Effect::GrantKeyword {
                target: NULL_OBJECT_ID,
                keyword: KeywordAbility::Flying,
                duration: Duration::EndOfTurn,
            },
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::grant_keyword(
                    other, other, KeywordAbility::Haste, Duration::EndOfTurn),
            },
        ],
    }
    .execute(&mut state);
    let new = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.id != other)
        .expect("the card is on the battlefield")
        .id;
    assert_ne!(new, card, "a new object (CR 400.7)");
    let subtypes = |state: &GameState, id| state.compute_characteristics(id).unwrap().subtypes;
    assert!(subtypes(&state, new).contains(angel));
    assert!(!subtypes(&state, other).contains(angel));
    assert!(state.has_keyword(new, &KeywordAbility::Flying));
    assert!(!state.has_keyword(other, &KeywordAbility::Flying));
    assert!(state.has_keyword(other, &KeywordAbility::Haste), "a real id is left alone");
    assert!(!state.has_keyword(new, &KeywordAbility::Haste));
    state.move_object_to_zone(new, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert!(
        !state
            .continuous_effects
            .iter()
            .any(|e| e.source == new && e.duration == Duration::WhileSourceOnBattlefield),
        "the effect bound to the permanent leaves with it"
    );
}
