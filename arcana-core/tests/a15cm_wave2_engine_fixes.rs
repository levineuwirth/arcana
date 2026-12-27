// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end fail-on-revert tests for A1.5cm–A1.5cp (engine defects surfaced
//! during Wave 2 Foundations review).

use arcana_core::actions::Action;
use arcana_core::conditions;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry, SpellAbilityDef,
};
use arcana_core::sba::apply_state_based_actions;
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, PlayerId, PtValue, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

fn setup_main(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    s
}

fn pass_both_until_empty(mut state: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..40 {
        if state.stack.is_empty() && state.pending_trigger_queue.is_empty() {
            break;
        }
        let legal = legal_actions(&state, reg);
        // Abilities go on the stack in the engine's own order.
        let pass = legal
            .iter()
            .find(|a| matches!(a, Action::PassPriority))
            .cloned()
            .or_else(|| Catchup::new(false).missing(&state))
            .expect("PassPriority available while resolving stack");
        (state, _) = engine::step(state, pass, reg);
    }
    state
}

#[test]
fn a15cm_crewed_vehicle_seen_by_filters_targeting_cdas_and_equipment_sba() {
    let mut state = GameState::new(2, 0);

    // A Vehicle: printed Artifact only, 5/5 printed stats.
    let vehicle = state.allocate_object_id();
    let mut v_chars = Characteristics::default();
    v_chars.types = TypeLine::ARTIFACT.into();
    v_chars.power = Some(PtValue::Fixed(5));
    v_chars.toughness = Some(PtValue::Fixed(5));
    state.objects.insert(GameObject::new(
        vehicle,
        0,
        Zone::Battlefield,
        0,
        v_chars,
    ));

    // A Crusader-of-Odric-style */* creature whose P/T = creatures you control.
    let crusader = state.allocate_object_id();
    let mut c_chars = Characteristics::default();
    c_chars.types = TypeLine::CREATURE.into();
    c_chars.power = Some(PtValue::Star);
    c_chars.toughness = Some(PtValue::Star);
    state.objects.insert(GameObject::new(
        crusader,
        0,
        Zone::Battlefield,
        0,
        c_chars,
    ));
    state.add_continuous_effect(ContinuousEffect::self_pt_from_match(
        crusader,
        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        Duration::WhileSourceOnBattlefield,
    ));

    // An Equipment attached to the Vehicle with an attached_pt_per_match static
    // counting creatures you control (exercises recursion-proof Layer 7c count).
    let equip = state.allocate_object_id();
    let mut eq_chars = Characteristics::default();
    eq_chars.types = TypeLine::ARTIFACT.into();
    let mut eq_obj = GameObject::new(equip, 0, Zone::Battlefield, 0, eq_chars);
    eq_obj.attached_to = Some(vehicle);
    state.objects.insert(eq_obj);
    state.objects.get_mut(vehicle).unwrap().attachments.push(equip);
    state.add_continuous_effect(ContinuousEffect::attached_pt_per_match(
        equip,
        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        1,
        1,
        Duration::WhileSourceOnBattlefield,
    ));

    let creature_filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);

    // Uncrewed: Vehicle is NOT a creature.
    assert!(!creature_filter.matches(state.objects.get(vehicle).unwrap(), &state, 0));
    assert!(!TargetFilter::Creature.matches(
        &TargetChoice::Object(vehicle),
        &state,
        NULL_OBJECT_ID,
        0,
    ));
    assert!(!TargetFilter::Creature
        .enumerate_legal(&state, NULL_OBJECT_ID, 0)
        .contains(&TargetChoice::Object(vehicle)));
    assert_eq!(script::count_matching(&state, &creature_filter, 0), 1);
    assert_eq!(state.computed_power(crusader), Some(1));

    // Crew the Vehicle (Layer 4 AddType(CREATURE) until end of turn).
    state.add_continuous_effect(ContinuousEffect::add_type(
        vehicle,
        vehicle,
        TypeLine::CREATURE.into(),
        Duration::EndOfTurn,
    ));

    // Crewed: filters, TargetFilter::Creature / AnyTarget, script::count_matching,
    // Crusader's */* CDA, and attached_pt_per_match ALL see it as a creature.
    assert!(creature_filter.matches(state.objects.get(vehicle).unwrap(), &state, 0));
    assert!(TargetFilter::Creature.matches(
        &TargetChoice::Object(vehicle),
        &state,
        NULL_OBJECT_ID,
        0,
    ));
    assert!(TargetFilter::Creature
        .enumerate_legal(&state, NULL_OBJECT_ID, 0)
        .contains(&TargetChoice::Object(vehicle)));
    assert!(TargetFilter::AnyTarget.matches(
        &TargetChoice::Object(vehicle),
        &state,
        NULL_OBJECT_ID,
        0,
    ));
    assert_eq!(script::count_matching(&state, &creature_filter, 0), 2);
    assert_eq!(state.computed_power(crusader), Some(2));
    assert_eq!(state.computed_toughness(crusader), Some(2));
    // Vehicle is 5/5 + (+2/+2 from attached_pt_per_match for 2 creatures) = 7/7.
    assert_eq!(state.computed_power(vehicle), Some(7));

    // Equipment stays attached across SBA while the Vehicle is crewed.
    apply_state_based_actions(&mut state);
    assert_eq!(
        state.objects.get(equip).unwrap().attached_to,
        Some(vehicle),
        "Equipment must stay attached while Vehicle is crewed"
    );

    // Expire EndOfTurn effects: Vehicle stops being a creature and Equipment falls off on SBA.
    state.expire_end_of_turn_effects();
    apply_state_based_actions(&mut state);
    assert_eq!(
        state.objects.get(equip).unwrap().attached_to,
        None,
        "Equipment must detach once Vehicle stops being a creature"
    );
    assert_eq!(state.computed_power(crusader), Some(1));
}

#[test]
fn a15cn_morbid_ignores_planeswalker_deaths_and_survives_lki_release() {
    let mut state = GameState::new(2, 0);

    // 1. A planeswalker dies.
    let pw = state.allocate_object_id();
    let mut pw_chars = Characteristics::default();
    pw_chars.types = TypeLine::PLANESWALKER.into();
    pw_chars.loyalty = Some(3);
    state
        .objects
        .insert(GameObject::new(pw, 0, Zone::Battlefield, 0, pw_chars));

    state.move_object_to_zone(pw, Zone::Graveyard(0), MoveCause::StateBasedAction);
    assert!(
        state
            .event_log
            .iter()
            .any(|e| matches!(e, GameEvent::Dies { object_id } if *object_id == pw)),
        "planeswalker still emits GameEvent::Dies"
    );
    // Simulate stack emptying and LKI release before end step / main phase 2.
    state.retire_lki();
    state.release_held_lki();
    assert!(state.lki(pw).is_none(), "LKI released after stack emptied");

    assert_eq!(
        script::creatures_died_this_turn(&state),
        0,
        "planeswalker death must not trigger morbid"
    );
    assert_eq!(script::creatures_died_this_turn_controlled_by(&state, 0), 0);
    assert!(!conditions::a_creature_died_this_turn(&state));

    // 2. A normal creature dies (controlled by player 0) and a crewed Vehicle dies (player 1).
    let bear = state.allocate_object_id();
    let mut bear_chars = Characteristics::default();
    bear_chars.types = TypeLine::CREATURE.into();
    bear_chars.power = Some(PtValue::Fixed(2));
    bear_chars.toughness = Some(PtValue::Fixed(2));
    state
        .objects
        .insert(GameObject::new(bear, 0, Zone::Battlefield, 0, bear_chars));

    let vehicle = state.allocate_object_id();
    let mut v_chars = Characteristics::default();
    v_chars.types = TypeLine::ARTIFACT.into();
    v_chars.power = Some(PtValue::Fixed(4));
    v_chars.toughness = Some(PtValue::Fixed(4));
    state
        .objects
        .insert(GameObject::new(vehicle, 1, Zone::Battlefield, 0, v_chars));
    state.add_continuous_effect(ContinuousEffect::add_type(
        vehicle,
        vehicle,
        TypeLine::CREATURE.into(),
        Duration::EndOfTurn,
    ));

    state.move_object_to_zone(bear, Zone::Graveyard(0), MoveCause::SpellResolution);
    state.move_object_to_zone(vehicle, Zone::Graveyard(1), MoveCause::SpellResolution);
    state.retire_lki();
    state.release_held_lki();
    assert!(state.lki(bear).is_none());
    assert!(state.lki(vehicle).is_none());

    assert_eq!(
        script::creatures_died_this_turn(&state),
        2,
        "creature and crewed Vehicle deaths must count even after LKI release"
    );
    assert_eq!(script::creatures_died_this_turn_controlled_by(&state, 0), 1);
    assert_eq!(script::creatures_died_this_turn_controlled_by(&state, 1), 1);
    assert!(conditions::a_creature_died_this_turn(&state));
}

#[test]
fn a15co_copy_permanent_preserves_etb_persistent_triggers_and_activated_abilities() {
    let mut reg = CardRegistry::new();

    // Register a permanent with:
    //  - ETB trigger: gain 2 life
    //  - Landfall trigger (ZoneChange -> Battlefield): gain 5 life
    //  - Activated ability ({0}, no tap): gain 3 life
    let orig_name = reg.interner_mut().intern("Copyable Engine");
    let orig_chars = Characteristics {
        name: orig_name,
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    fn etb_gain_2(_s: &GameState, t: &PendingTrigger, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::GainLife { player: t.controller, amount: 2 }]
    }
    fn landfall_gain_5(_s: &GameState, t: &PendingTrigger, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::GainLife { player: t.controller, amount: 5 }]
    }
    fn act_gain_3(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::GainLife { player: ctx.controller, amount: 3 }]
    }
    let orig_cid = reg.register(
        CardDefinition::new(orig_name, orig_chars.clone())
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_gain_2,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::permanent()
                        .with_types(TypeLine::LAND.into())
                        .controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: landfall_gain_5,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{0}: Gain 3 life.".into(),
                cost: ActivationCost::default(),
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: act_gain_3,
            }),
    );

    // Register a free sorcery that copies target creature you control (Self-Reflection shape).
    let copy_name = reg.interner_mut().intern("Test Clone Spell");
    let copy_chars = Characteristics {
        name: copy_name,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    fn copy_resolve(_s: &GameState, entry: &StackEntry, _r: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::CopyPermanent { target: *id }]
    }
    let copy_cid = reg.register(
        CardDefinition::new(copy_name, copy_chars.clone()).with_spell_ability(SpellAbilityDef {
            text: "Create a token that's a copy of target creature you control.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: copy_resolve,
        }),
    );

    // Register a basic land to trigger landfall.
    let land_name = reg.interner_mut().intern("Test Island");
    let land_chars = Characteristics {
        name: land_name,
        types: TypeLine::LAND.into(),
        ..Default::default()
    };
    let land_cid = reg.register(CardDefinition::new(land_name, land_chars.clone()));

    let mut state = setup_main(0);
    state.players[0].land_plays_remaining = 1;

    let orig_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        orig_id,
        0,
        Zone::Battlefield,
        orig_cid,
        orig_chars,
    ));
    let spell_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        spell_id,
        0,
        Zone::Hand(0),
        copy_cid,
        copy_chars,
    ));
    let land_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        land_id,
        0,
        Zone::Hand(0),
        land_cid,
        land_chars,
    ));

    // Cast the copy spell targeting orig_id and let it + the token's ETB resolve.
    let cast = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_id))
        .expect("copy spell castable");
    let (state, _) = engine::step(state, cast, &reg);
    let state = pass_both_until_empty(state, &reg);

    // 1. Token copy exists with card_id preserved, and its ETB trigger gave +2 life.
    let token_id = state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token)
        .expect("token copy created")
        .id;
    assert_eq!(state.objects.get(token_id).unwrap().card_id, orig_cid);
    assert_eq!(
        state.player(0).life,
        22,
        "token copy's own SelfEntersBattlefield trigger must fire (+2 life)"
    );

    // 2. Play a land: BOTH original and token copy fire landfall (+5 + +5 = +10 life).
    let play_land = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == land_id))
        .expect("land playable");
    let (state, _) = engine::step(state, play_land, &reg);
    let state = pass_both_until_empty(state, &reg);
    assert_eq!(
        state.player(0).life,
        32,
        "both original and token copy must fire landfall (+10 life total)"
    );

    // 3. Token copy's activated ability is legal and resolves (+3 life).
    let activate_token = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == token_id))
        .expect("token copy must expose its copied activated ability");
    let (state, _) = engine::step(state, activate_token, &reg);
    let state = pass_both_until_empty(state, &reg);
    assert_eq!(state.player(0).life, 35);
}

#[test]
fn a15cp_etb_zone_change_trigger_checks_battlefield_controller_not_previous_zone() {
    let mut reg = CardRegistry::new();

    // Watcher controlled by Player 0:
    //  - Trigger 1 (Authority-of-the-Consuls shape): "Whenever a creature enters
    //    under an opponent's control, you gain 1 life."
    //  - Trigger 2: "Whenever a creature enters under your control, you gain 10 life."
    let watcher_name = reg.interner_mut().intern("Controller Watcher");
    let watcher_chars = Characteristics {
        name: watcher_name,
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    fn gain_1(_s: &GameState, t: &PendingTrigger, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::GainLife { player: t.controller, amount: 1 }]
    }
    fn gain_10(_s: &GameState, t: &PendingTrigger, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::GainLife { player: t.controller, amount: 10 }]
    }
    let watcher_cid = reg.register(
        CardDefinition::new(watcher_name, watcher_chars.clone())
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::Opponent),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: gain_1,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: gain_10,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    );

    // Free instant that puts target exiled creature card onto the battlefield
    // under its caster's control (cross-seat reanimation / steal from exile).
    let steal_name = reg.interner_mut().intern("Steal From Exile");
    let steal_chars = Characteristics {
        name: steal_name,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    fn steal_resolve(_s: &GameState, entry: &StackEntry, _r: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::ReturnFromExileUnderControl {
            target: *id,
            controller: entry.controller,
        }]
    }
    let steal_cid = reg.register(
        CardDefinition::new(steal_name, steal_chars.clone()).with_spell_ability(SpellAbilityDef {
            text: "Put target creature card in exile onto the battlefield under your control."
                .into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Card {
                    zone: Zone::Exile,
                    filter: ObjectFilter::creature(),
                },
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: steal_resolve,
        }),
    );

    let mut state = setup_main(0);

    let watcher_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        watcher_id,
        0,
        Zone::Battlefield,
        watcher_cid,
        watcher_chars,
    ));

    let mut c_chars = Characteristics::default();
    c_chars.types = TypeLine::CREATURE.into();
    c_chars.power = Some(PtValue::Fixed(2));
    c_chars.toughness = Some(PtValue::Fixed(2));

    // Case A: Player 0 steals Player 1's creature from exile under Player 0's control.
    let opp_exiled = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        opp_exiled,
        1, // owned by Player 1 (previous-zone controller = 1)
        Zone::Exile,
        0,
        c_chars.clone(),
    ));
    let p0_steal = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        p0_steal,
        0,
        Zone::Hand(0),
        steal_cid,
        steal_chars.clone(),
    ));

    let cast_a = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p0_steal))
        .expect("p0 steal castable");
    let (state, _) = engine::step(state, cast_a, &reg);
    let mut state = pass_both_until_empty(state, &reg);

    assert_eq!(
        state.player(0).life,
        30,
        "putting opponent's card onto the battlefield under YOUR control must fire 'your control' (+10) and NOT 'opponent's control' (+1)"
    );

    // Case B: Player 1 steals Player 0's creature from exile under Player 1's control.
    let p0_exiled = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        p0_exiled,
        0, // owned by Player 0 (previous-zone controller = 0)
        Zone::Exile,
        0,
        c_chars,
    ));
    let p1_steal = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        p1_steal,
        1,
        Zone::Hand(1),
        steal_cid,
        steal_chars,
    ));
    state.priority.give_to(1);

    let cast_b = legal_actions(&state, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p1_steal))
        .expect("p1 steal castable");
    let (state, _) = engine::step(state, cast_b, &reg);
    let state = pass_both_until_empty(state, &reg);

    assert_eq!(
        state.player(0).life,
        31,
        "opponent putting YOUR card onto the battlefield under THEIR control must fire 'opponent's control' (+1) and NOT 'your control' (+10)"
    );
}

#[test]
fn a15cm_kolaghan_cda_plus_crewed_vehicle_and_mutual_cdas_do_not_overflow() {
    // Exact Kolaghan Forerunners CDA pattern: calls `script::count_matching`
    // with a creature type filter from inside Layer 7a (`SetBasePtFromCda`).
    fn kolaghan_cda(state: &GameState, source: arcana_core::ObjectId) -> (i32, i32) {
        let ctrl = state.objects.get(source).map(|o| o.controller).unwrap_or(0);
        let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
        let n = script::count_matching(state, &filter, ctrl) as i32;
        (n, 3)
    }

    let mut state = GameState::new(2, 0);

    // Put a crewed Vehicle on the battlefield (so `may_change_types()` is true).
    let vehicle = state.allocate_object_id();
    let mut v_chars = Characteristics::default();
    v_chars.types = TypeLine::ARTIFACT.into();
    v_chars.power = Some(PtValue::Fixed(5));
    v_chars.toughness = Some(PtValue::Fixed(5));
    state.objects.insert(GameObject::new(
        vehicle,
        0,
        Zone::Battlefield,
        0,
        v_chars,
    ));
    state.add_continuous_effect(ContinuousEffect::add_type(
        vehicle,
        vehicle,
        TypeLine::CREATURE.into(),
        Duration::EndOfTurn,
    ));

    // Put ONE Kolaghan-style CDA creature on the battlefield.
    let mut cdas = Vec::new();
    let add_cda = |s: &mut GameState| {
        let id = s.allocate_object_id();
        let mut chars = Characteristics::default();
        chars.types = TypeLine::CREATURE.into();
        chars.power = Some(PtValue::Star);
        chars.toughness = Some(PtValue::Fixed(3));
        s.objects
            .insert(GameObject::new(id, 0, Zone::Battlefield, 0, chars));
        s.add_continuous_effect(ContinuousEffect::self_pt_cda(
            id,
            kolaghan_cda,
            Duration::WhileSourceOnBattlefield,
        ));
        id
    };

    let k1 = add_cda(&mut state);
    cdas.push(k1);
    assert_eq!(
        state.computed_power(k1),
        Some(2),
        "single Kolaghan CDA must not overflow and must count itself + crewed Vehicle"
    );
    assert_eq!(state.computed_toughness(k1), Some(3));
    assert!(state.is_creature_now(k1));

    // Mutual / N-way CDA stress: 10 Kolaghan CDAs + 1 crewed Vehicle = 11 creatures.
    // Must complete linearly without stack overflow or O(N!) blowup.
    for _ in 0..9 {
        cdas.push(add_cda(&mut state));
    }
    for &id in &cdas {
        assert_eq!(state.computed_power(id), Some(11));
        assert_eq!(state.computed_toughness(id), Some(3));
    }

    // Moving a CDA creature off the battlefield while a crewed Vehicle is live
    // calls `is_creature_now` inside `move_object_to_zone` — must not overflow.
    state.move_object_to_zone(k1, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert_eq!(state.computed_power(cdas[1]), Some(10));
}

#[test]
fn a15cm_convoke_crew_controls_a_creature_planeswalker_supertypes_and_changeling() {
    let mut reg = CardRegistry::new();

    // 1. Convoke {1} instant (castable with 0 mana only by convoking an untapped creature).
    let convoke_name = reg.interner_mut().intern("Test Convoke");
    let convoke_chars = Characteristics {
        name: convoke_name,
        mana_cost: Some(ManaCost::parse("{1}").unwrap()),
        colors: ColorSet::new(),
        types: TypeLine::INSTANT.into(),
        keywords: vec![KeywordAbility::Convoke],
        ..Default::default()
    };
    fn noop_spell(_s: &GameState, _e: &StackEntry, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::GainLife { player: 0, amount: 1 }]
    }
    let convoke_cid = reg.register(
        CardDefinition::new(convoke_name, convoke_chars.clone()).with_spell_ability(
            SpellAbilityDef {
                text: "Convoke. Gain 1 life.".into(),
                target_requirements: Vec::new(),
                modal: None,
                effect: noop_spell,
            },
        ),
    );

    // 2. Vehicle B with Crew 3 activated ability.
    let veh_b_name = reg.interner_mut().intern("Test Vehicle B");
    let veh_b_chars = Characteristics {
        name: veh_b_name,
        types: TypeLine::ARTIFACT.into(),
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };
    fn crew_self(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::InstallContinuousEffect {
            effect: ContinuousEffect::add_type(
                ctx.source,
                ctx.source,
                TypeLine::CREATURE.into(),
                Duration::EndOfTurn,
            ),
        }]
    }
    let veh_b_cid = reg.register(
        CardDefinition::new(veh_b_name, veh_b_chars.clone()).with_activated_ability(
            ActivatedAbilityDef {
                text: "Crew 3".into(),
                cost: ActivationCost {
                    crew: Some(3),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: crew_self,
            },
        ),
    );

    let mut state = setup_main(0);

    // Put Vehicle A (uncrewed 4/4 Artifact), Vehicle B (Crew 3), and Convoke spell in hand.
    let veh_a = state.allocate_object_id();
    let mut veh_a_chars = Characteristics::default();
    veh_a_chars.types = TypeLine::ARTIFACT.into();
    veh_a_chars.power = Some(PtValue::Fixed(4));
    veh_a_chars.toughness = Some(PtValue::Fixed(4));
    state.objects.insert(GameObject::new(
        veh_a,
        0,
        Zone::Battlefield,
        0,
        veh_a_chars,
    ));

    let veh_b = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        veh_b,
        0,
        Zone::Battlefield,
        veh_b_cid,
        veh_b_chars,
    ));

    let spell_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        spell_id,
        0,
        Zone::Hand(0),
        convoke_cid,
        convoke_chars,
    ));

    // Before crewing Vehicle A: controls_a_creature is false, neither Convoke nor Crew 3 is legal.
    assert!(!conditions::controls_a_creature(&state, NULL_OBJECT_ID, 0));
    let before = legal_actions(&state, &reg);
    assert!(!before
        .iter()
        .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_id)));
    assert!(!before
        .iter()
        .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == veh_b)));

    // Crew Vehicle A: now controls_a_creature is true, Crew 3 on Vehicle B is legal,
    // and Convoke casting + engine resolution tapping Vehicle A succeeds.
    state.add_continuous_effect(ContinuousEffect::add_type(
        veh_a,
        veh_a,
        TypeLine::CREATURE.into(),
        Duration::EndOfTurn,
    ));
    assert!(conditions::controls_a_creature(&state, NULL_OBJECT_ID, 0));
    let after = legal_actions(&state, &reg);
    assert!(
        after
            .iter()
            .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == veh_b)),
        "crewed Vehicle A must be eligible to pay Crew 3 on Vehicle B"
    );
    let cast_convoke = after
        .iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_id))
        .cloned()
        .expect("crewed Vehicle A must be eligible to convoke {1}");
    let (mut state, _) = engine::step(state, cast_convoke, &reg);
    assert!(
        state.objects.get(veh_a).unwrap().is_tapped(),
        "engine must accept crewed Vehicle A as a convoke tap"
    );
    state = pass_both_until_empty(state, &reg);
    assert_eq!(state.player(0).life, 21);

    // 3. `is_planeswalker_now`: permanent animated into a Planeswalker matches AnyTarget.
    let anim_pw = state.allocate_object_id();
    let mut apw_chars = Characteristics::default();
    apw_chars.types = TypeLine::ENCHANTMENT.into();
    state.objects.insert(GameObject::new(
        anim_pw,
        1,
        Zone::Battlefield,
        0,
        apw_chars,
    ));
    assert!(!TargetFilter::AnyTarget.matches(
        &TargetChoice::Object(anim_pw),
        &state,
        NULL_OBJECT_ID,
        0,
    ));
    state.add_continuous_effect(ContinuousEffect::add_type(
        anim_pw,
        anim_pw,
        TypeLine::PLANESWALKER.into(),
        Duration::EndOfTurn,
    ));
    assert!(TargetFilter::AnyTarget.matches(
        &TargetChoice::Object(anim_pw),
        &state,
        NULL_OBJECT_ID,
        0,
    ));
    assert!(TargetFilter::AnyTarget
        .enumerate_legal(&state, NULL_OBJECT_ID, 0)
        .contains(&TargetChoice::ObjectOrPlayer(
            arcana_core::targets::ObjectOrPlayer::Object(anim_pw)
        )));

    // 4. `supertypes` layer-awareness: `add_supertypes(LEGENDARY)` matches legendary filter.
    let leg_filter = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY));
    assert!(!leg_filter.matches(state.objects.get(veh_a).unwrap(), &state, 0));
    state.add_continuous_effect(ContinuousEffect::add_supertypes(
        veh_a,
        veh_a,
        SupertypeSet(SupertypeSet::LEGENDARY),
        Duration::EndOfTurn,
    ));
    assert!(leg_filter.matches(state.objects.get(veh_a).unwrap(), &state, 0));

    // 5. Changeling branch in `count_matching_pre_pt`: a printed-Changeling creature
    // (no printed Goblin subtype, every_creature_type = false) counts as a Goblin.
    let goblin = reg.interner_mut().intern("Goblin");
    let changeling = state.allocate_object_id();
    let mut ch_chars = Characteristics::default();
    ch_chars.types = TypeLine::CREATURE.into();
    ch_chars.power = Some(PtValue::Fixed(2));
    ch_chars.toughness = Some(PtValue::Fixed(2));
    ch_chars.keywords = vec![KeywordAbility::Changeling];
    state.objects.insert(GameObject::new(
        changeling,
        0,
        Zone::Battlefield,
        0,
        ch_chars,
    ));

    let goblin_cda = state.allocate_object_id();
    let mut gc_chars = Characteristics::default();
    gc_chars.types = TypeLine::CREATURE.into();
    gc_chars.power = Some(PtValue::Star);
    gc_chars.toughness = Some(PtValue::Star);
    state.objects.insert(GameObject::new(
        goblin_cda,
        0,
        Zone::Battlefield,
        0,
        gc_chars,
    ));
    state.add_continuous_effect(ContinuousEffect::self_pt_from_match(
        goblin_cda,
        ObjectFilter::creature()
            .controlled_by(ControllerConstraint::You)
            .with_subtype_sym(goblin),
        Duration::WhileSourceOnBattlefield,
    ));
    assert_eq!(
        state.computed_power(goblin_cda),
        Some(1),
        "printed Changeling must count as a Goblin in count_matching_pre_pt"
    );
}
