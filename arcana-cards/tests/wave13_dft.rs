// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 13 (`dft` — Aetherdrift):
//! - `Thunderous Velocipede`: printed `.with_replacements` (+1 counter for MV<=4, +3 for MV>=5)
//!   on other creatures and noncreature Vehicles, non-self (CR 614.12), ignores opponent
//! - `Webstrike Elite`: `Cycling {X}{G}{G}` + self-cycled trigger narrowed to `CmcCondition::Eq(X)`
//! - `Lumbering Worldwagon`: `*/4` CDA (including off-battlefield per A1.5ef) + `Effect::May` ramp
//! - `Repurposing Bay`: sacrifices another artifact and tutors MV+1 artifact from library
//! - `Spectacular Pileup`: removes Indestructible EOT and destroys creatures + uncrewed Vehicles
//! - `Stall Out`: 2-clause Creature/Vehicle modal taps and places 3 stun counters (CR 122.1d)
//! - `Trade the Helm`: exchanges control of artifact/creature, aborts cleanly if one target leaves
//! - `Trip Up`: `Effect::May` prompted to target's owner (top vs bottom of library)
//! - `Aatchik, Emerald Radian`: counts artifact/creature GY without double-counting artifact
//!   creatures + another-Insect dies counter & opponent life loss
//! - `Collision Course` (disjoint creature + uncrewed Vehicle count), `Broodheart Engine`
//!   (reanimates Vehicle from own GY), `Scrap Compactor` (destroys uncrewed Vehicle)
//! - `Voyager Glidecar` (tap 3 other creatures), `Voyage Home` (Affinity for artifacts),
//!   `Detention Chariot` (`ExileUntilSourceLeaves` return on leave)

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::stack::ModeChoice;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn setup_phase(active: PlayerId, phase: Phase, step: Step) -> GameState {
    let mut s = GameState::new(2, 42);
    s.turn.active_player = active;
    s.turn.phase = phase;
    s.turn.step = step;
    s.priority.give_to(active);
    s
}

fn setup_main_phase(active: PlayerId) -> GameState {
    setup_phase(active, Phase::PreCombatMain, Step::Main)
}

fn add_mana(s: &mut GameState, player: PlayerId, color: ManaColor, count: usize) {
    for _ in 0..count {
        s.player_mut(player)
            .mana_pool
            .add(ManaUnit::plain(color, NULL_OBJECT_ID));
    }
}

fn put_card(
    s: &mut GameState,
    reg: &CardRegistry,
    owner: PlayerId,
    zone: Zone,
    cid: CardId,
) -> ObjectId {
    let id = s.allocate_object_id();
    let def = reg.get(cid).expect("card registered");
    let obj = GameObject::new(id, owner, zone, cid, def.base_characteristics.clone());
    s.objects.insert(obj);
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    } else if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

fn step_matching<F>(s: GameState, reg: &CardRegistry, pred: F, what: &str) -> GameState
where
    F: Fn(&Action) -> bool,
{
    let legal = legal_actions(&s, reg);
    let act = legal
        .iter()
        .find(|a| pred(a))
        .unwrap_or_else(|| {
            panic!(
                "missing legal action `{what}`; pending_choice={:?}, step={:?}, legal={:?}",
                s.pending_choice, s.turn.step, legal
            )
        })
        .clone();
    let (ns, _) = engine::step(s, act, reg);
    ns
}

fn pass_once(s: GameState, reg: &CardRegistry) -> GameState {
    step_matching(s, reg, |a| matches!(a, Action::PassPriority), "pass priority")
}

fn pass_until_choice_or_stack_empty(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..48 {
        if s.pending_choice.is_some() || s.stack_size() == 0 {
            break;
        }
        s = pass_once(s, reg);
    }
    s
}

fn cast_and_resolve(mut s: GameState, reg: &CardRegistry, card_obj: ObjectId) -> GameState {
    s = step_matching(
        s,
        reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card_obj),
        "cast spell",
    );
    pass_until_choice_or_stack_empty(s, reg)
}

#[test]
fn thunderous_velocipede_gives_one_or_three_counters_to_other_creatures_and_vehicles() {
    let mut reg = CardRegistry::new();
    let velo_cid = arcana_cards::dft::thunderous_velocipede::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg); // MV 2 creature
    let unit_cid = arcana_cards::dft::air_response_unit::register(&mut reg); // MV 3 Vehicle
    let rambler_cid = arcana_cards::dft::broadcast_rambler::register(&mut reg); // MV 5 Vehicle + Thopter token
    let mut s = setup_main_phase(0);

    // Cast Thunderous Velocipede -> must NOT buff itself (0 counters).
    let velo_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), velo_cid);
    add_mana(&mut s, 0, ManaColor::Green, 3);
    s = cast_and_resolve(s, &reg, velo_hand);
    let velo_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == velo_cid)
        .expect("Velocipede on battlefield")
        .id;
    assert_eq!(s.objects.get(velo_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 0);

    // Cast MV-2 creature -> enters with 1 +1/+1 counter.
    let bear_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), bear_cid);
    add_mana(&mut s, 0, ManaColor::Green, 2);
    s = cast_and_resolve(s, &reg, bear_hand);
    let bear_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == bear_cid && o.controller == 0)
        .unwrap()
        .id;
    assert_eq!(s.objects.get(bear_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);

    // Cast MV-3 noncreature Vehicle -> enters with 1 +1/+1 counter.
    let unit_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), unit_cid);
    add_mana(&mut s, 0, ManaColor::White, 3);
    s = cast_and_resolve(s, &reg, unit_hand);
    let unit_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == unit_cid)
        .unwrap()
        .id;
    assert_eq!(s.objects.get(unit_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);

    // Cast MV-5 noncreature Vehicle -> enters with 3 +1/+1 counters, and its 1/1 Thopter token (MV 0) gets 1!
    let rambler_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), rambler_cid);
    add_mana(&mut s, 0, ManaColor::White, 5);
    s = cast_and_resolve(s, &reg, rambler_hand);
    let rambler_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == rambler_cid)
        .unwrap()
        .id;
    let thopter_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token && o.controller == 0)
        .expect("Thopter token created")
        .id;
    assert_eq!(s.objects.get(rambler_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 3);
    assert_eq!(s.objects.get(thopter_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);

    // Opponent's creature enters with 0 counters.
    s.turn.active_player = 1;
    s.priority.give_to(1);
    let opp_bear_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), bear_cid);
    add_mana(&mut s, 1, ManaColor::Green, 2);
    s = cast_and_resolve(s, &reg, opp_bear_hand);
    let opp_bear_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == bear_cid && o.controller == 1)
        .unwrap()
        .id;
    assert_eq!(s.objects.get(opp_bear_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 0);
}

#[test]
fn webstrike_elite_cycling_x_destroys_exact_mv_artifact_or_enchantment() {
    let mut reg = CardRegistry::new();
    let elite_cid = arcana_cards::dft::webstrike_elite::register(&mut reg);
    let bauble_cid = arcana_cards::dft::grim_bauble::register(&mut reg); // MV 1 artifact
    let engine_cid = arcana_cards::dft::broodheart_engine::register(&mut reg); // MV 2 artifact
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);

    let elite = put_card(&mut s, &reg, 0, Zone::Hand(0), elite_cid);
    put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
    let mv1_art = put_card(&mut s, &reg, 1, Zone::Battlefield, bauble_cid);
    let mv2_art = put_card(&mut s, &reg, 1, Zone::Battlefield, engine_cid);

    // Cycle with X = 2 -> total cost {2}{G}{G} = 4 green mana.
    add_mana(&mut s, 0, ManaColor::Green, 4);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, additional_costs, .. }
                if *source == elite
                    && additional_costs.iter().any(|c| matches!(c, arcana_core::actions::AdditionalCostPayment::ActivationX(2)))
        ),
        "cycle Webstrike Elite for X=2",
    );

    // Pending target choice must allow mv2_art (MV 2) and refuse mv1_art (MV 1)!
    let legal = legal_actions(&s, &reg);
    assert!(
        legal.iter().any(|a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(mv2_art)]
        )),
        "X=2 cycling trigger must allow MV-2 artifact"
    );
    assert!(
        !legal.iter().any(|a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(mv1_art)]
        )),
        "X=2 cycling trigger must NOT allow MV-1 artifact"
    );

    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(mv2_art)]
        ),
        "choose mv2_art",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    assert!(s.objects.get(mv2_art).is_none_or(|o| o.zone != Zone::Battlefield));
    assert_eq!(s.objects.get(mv1_art).unwrap().zone, Zone::Battlefield);
    assert_eq!(s.objects.objects_in_zone(Zone::Hand(0)).count(), 1, "cycling drew 1 card");
}

#[test]
fn lumbering_worldwagon_cda_and_may_basic_land_ramp() {
    let mut reg = CardRegistry::new();
    let wagon_cid = arcana_cards::dft::lumbering_worldwagon::register(&mut reg);
    let forest_cid = arcana_cards::lea::forest::register(&mut reg);
    let mut s = setup_main_phase(0);

    for _ in 0..3 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, forest_cid);
    }
    let lib_forest = put_card(&mut s, &reg, 0, Zone::Library(0), forest_cid);
    let wagon_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), wagon_cid);

    // Off-battlefield `*` CDA (A1.5ef): power in hand is 3 (lands you control).
    assert_eq!(s.computed_power(wagon_hand), Some(3));

    add_mana(&mut s, 0, ManaColor::Green, 3);
    s = cast_and_resolve(s, &reg, wagon_hand);
    // ETB prompts Effect::May -> answer Yes, then pick lib_forest.
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: true }, .. }),
        "accept Worldwagon ETB ramp",
    );
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::PickCards { picked },
                ..
            } if picked == &vec![lib_forest]
        ),
        "pick basic Forest from library",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    let wagon_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == wagon_cid)
        .unwrap()
        .id;
    let forests_on_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.card_id == forest_cid && o.controller == 0)
        .count();
    assert_eq!(forests_on_bf, 4, "4th Forest entered tapped");
    assert_eq!(s.computed_power(wagon_bf), Some(4), "Worldwagon power updated to 4");
}

#[test]
fn repurposing_bay_sacrifices_artifact_and_tutors_mv_plus_one() {
    let mut reg = CardRegistry::new();
    let bay_cid = arcana_cards::dft::repurposing_bay::register(&mut reg);
    let eng_cid = arcana_cards::dft::broodheart_engine::register(&mut reg); // MV 2
    let unit_cid = arcana_cards::dft::air_response_unit::register(&mut reg); // MV 3
    let rambler_cid = arcana_cards::dft::broadcast_rambler::register(&mut reg); // MV 5
    let mut s = setup_main_phase(0);

    let bay = put_card(&mut s, &reg, 0, Zone::Battlefield, bay_cid);
    let sac_art = put_card(&mut s, &reg, 0, Zone::Battlefield, eng_cid);
    let mv3_lib = put_card(&mut s, &reg, 0, Zone::Library(0), unit_cid);
    let mv5_lib = put_card(&mut s, &reg, 0, Zone::Library(0), rambler_cid);

    add_mana(&mut s, 0, ManaColor::Blue, 2);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, additional_costs, .. }
                if *source == bay
                    && additional_costs.iter().any(|c| matches!(c, arcana_core::actions::AdditionalCostPayment::Sacrifice(id) if *id == sac_art))
        ),
        "activate Repurposing Bay sacrificing Broodheart Engine",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    // Must offer mv3_lib (MV 2+1=3) and NOT mv5_lib!
    let legal = legal_actions(&s, &reg);
    assert!(legal.iter().any(|a| matches!(
        a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
            if picked == &vec![mv3_lib]
    )));
    assert!(!legal.iter().any(|a| matches!(
        a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
            if picked.contains(&mv5_lib)
    )));
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
                if picked == &vec![mv3_lib]
        ),
        "pick MV-3 Air Response Unit",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.objects.objects_in_zone(Zone::Battlefield).any(|o| o.card_id == unit_cid));
}

#[test]
fn spectacular_pileup_strips_indestructible_and_destroys_creatures_and_vehicles() {
    let mut reg = CardRegistry::new();
    let pileup_cid = arcana_cards::dft::spectacular_pileup::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let unit_cid = arcana_cards::dft::air_response_unit::register(&mut reg);
    let bauble_cid = arcana_cards::dft::grim_bauble::register(&mut reg);
    let mut s = setup_main_phase(0);

    let indest_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    s.objects
        .get_mut(indest_bear)
        .unwrap()
        .characteristics
        .keywords
        .push(KeywordAbility::Indestructible);
    let uncrewed_vehicle = put_card(&mut s, &reg, 1, Zone::Battlefield, unit_cid);
    let plain_artifact = put_card(&mut s, &reg, 1, Zone::Battlefield, bauble_cid);

    let pileup = put_card(&mut s, &reg, 0, Zone::Hand(0), pileup_cid);
    add_mana(&mut s, 0, ManaColor::White, 5);
    s = cast_and_resolve(s, &reg, pileup);

    assert!(s.objects.get(indest_bear).is_none_or(|o| o.zone != Zone::Battlefield));
    assert!(s.objects.get(uncrewed_vehicle).is_none_or(|o| o.zone != Zone::Battlefield));
    assert_eq!(s.objects.get(plain_artifact).unwrap().zone, Zone::Battlefield);
}

#[test]
fn stall_out_taps_and_places_three_stun_counters_on_vehicle_or_creature() {
    let mut reg = CardRegistry::new();
    let stall_cid = arcana_cards::dft::stall_out::register(&mut reg);
    let unit_cid = arcana_cards::dft::air_response_unit::register(&mut reg);
    let bauble_cid = arcana_cards::dft::grim_bauble::register(&mut reg);
    let mut s = setup_main_phase(0);

    let vehicle = put_card(&mut s, &reg, 1, Zone::Battlefield, unit_cid);
    let plain_art = put_card(&mut s, &reg, 1, Zone::Battlefield, bauble_cid);
    let stall = put_card(&mut s, &reg, 0, Zone::Hand(0), stall_cid);
    add_mana(&mut s, 0, ManaColor::Blue, 2);

    // Must NOT target a non-Vehicle artifact.
    assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
        a,
        Action::CastSpell { object_id, targets, .. }
            if *object_id == stall && targets.targets == vec![TargetChoice::Object(plain_art)]
    )));

    // Target uncrewed Vehicle -> taps it and adds 3 stun counters.
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == stall && targets.targets == vec![TargetChoice::Object(vehicle)]
        ),
        "cast Stall Out targeting Vehicle",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    assert!(s.objects.get(vehicle).unwrap().status.tapped);
    assert_eq!(s.objects.get(vehicle).unwrap().count_counters(CounterKind::Stun), 3);

    // Attempting to untap removes 1 stun counter instead of untapping (CR 122.1d).
    s.untap_object(vehicle);
    assert!(s.objects.get(vehicle).unwrap().status.tapped);
    assert_eq!(s.objects.get(vehicle).unwrap().count_counters(CounterKind::Stun), 2);
}

#[test]
fn trade_the_helm_swaps_control_and_aborts_if_one_target_leaves() {
    let mut reg = CardRegistry::new();
    let trade_cid = arcana_cards::dft::trade_the_helm::register(&mut reg);
    let bauble_cid = arcana_cards::dft::grim_bauble::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let skycrash_cid = arcana_cards::dft::skycrash::register(&mut reg);

    // 1. Clean exchange.
    {
        let mut s = setup_main_phase(0);
        let my_art = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble_cid);
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let trade = put_card(&mut s, &reg, 0, Zone::Hand(0), trade_cid);
        add_mana(&mut s, 0, ManaColor::Blue, 5);

        s = step_matching(
            s,
            &reg,
            |a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == trade
                        && targets.targets == vec![TargetChoice::Object(my_art), TargetChoice::Object(opp_bear)]
            ),
            "cast Trade the Helm",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.get(my_art).unwrap().controller, 1);
        assert_eq!(s.objects.get(opp_bear).unwrap().controller, 0);
    }

    // 2. If my_art is destroyed in response, exchange does NOT happen (CR 701.10a).
    {
        let mut s = setup_main_phase(0);
        let my_art = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble_cid);
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let trade = put_card(&mut s, &reg, 0, Zone::Hand(0), trade_cid);
        let skycrash = put_card(&mut s, &reg, 1, Zone::Hand(1), skycrash_cid);
        add_mana(&mut s, 0, ManaColor::Blue, 5);
        add_mana(&mut s, 1, ManaColor::Red, 2);

        s = step_matching(
            s,
            &reg,
            |a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == trade
                        && targets.targets == vec![TargetChoice::Object(my_art), TargetChoice::Object(opp_bear)]
            ),
            "cast Trade the Helm",
        );
        // P0 passes priority to P1; P1 destroys my_art with Skycrash.
        s = pass_once(s, &reg);
        s = step_matching(
            s,
            &reg,
            |a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == skycrash && targets.targets == vec![TargetChoice::Object(my_art)]
            ),
            "P1 Skycrashes my_art in response",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.get(opp_bear).unwrap().controller, 1, "opp_bear must stay with P1");
    }
}

#[test]
fn trip_up_asks_owner_top_or_bottom() {
    let mut reg = CardRegistry::new();
    let trip_cid = arcana_cards::dft::trip_up::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let forest_cid = arcana_cards::lea::forest::register(&mut reg);

    for put_on_top in [true, false] {
        let mut s = setup_main_phase(0);
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let _lib_card = put_card(&mut s, &reg, 1, Zone::Library(1), forest_cid);
        let trip = put_card(&mut s, &reg, 0, Zone::Hand(0), trip_cid);
        add_mana(&mut s, 0, ManaColor::Blue, 4);

        s = step_matching(
            s,
            &reg,
            |a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == trip && targets.targets == vec![TargetChoice::Object(opp_bear)]
            ),
            "cast Trip Up",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        let pc = s.pending_choice.as_ref().expect("owner prompted YesNo");
        assert_eq!(pc.choosing_player, 1, "owner (P1) must make the top/bottom choice");
        s = step_matching(
            s,
            &reg,
            |a| matches!(
                a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. }
                    if *answer == put_on_top
            ),
            "answer top/bottom",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        let lib = &s.player(1).library_top_to_bottom;
        assert_eq!(lib.len(), 2);
        let bear_pos = if put_on_top { lib[0] } else { lib[1] };
        assert_eq!(s.objects.get(bear_pos).unwrap().card_id, bear_cid);
    }
}

#[test]
fn aatchik_counts_artifact_creature_once_and_triggers_on_other_insect_death() {
    let mut reg = CardRegistry::new();
    let aatchik_cid = arcana_cards::dft::aatchik_emerald_radian::register(&mut reg);
    let quick_cid = arcana_cards::dft::voyager_quickwelder::register(&mut reg); // Artifact Creature
    let bauble_cid = arcana_cards::dft::grim_bauble::register(&mut reg); // Artifact
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg); // Creature
    let sky_cid = arcana_cards::dft::skycrash::register(&mut reg); // Instant (not counted)
    let spray_cid = arcana_cards::dft::locust_spray::register(&mut reg);
    let mut s = setup_main_phase(0);

    put_card(&mut s, &reg, 0, Zone::Graveyard(0), quick_cid);
    put_card(&mut s, &reg, 0, Zone::Graveyard(0), bauble_cid);
    put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_cid);
    put_card(&mut s, &reg, 0, Zone::Graveyard(0), sky_cid);

    let aatchik_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), aatchik_cid);
    add_mana(&mut s, 0, ManaColor::Black, 5);
    add_mana(&mut s, 0, ManaColor::Green, 1);
    s = cast_and_resolve(s, &reg, aatchik_hand);

    let aatchik_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == aatchik_cid)
        .unwrap()
        .id;
    let insect_tokens: Vec<ObjectId> = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && o.controller == 0)
        .map(|o| o.id)
        .collect();
    assert_eq!(insect_tokens.len(), 3, "Artifact Creature counted once (3 total, not 4)");

    // Kill one 1/1 Insect token with Locust Spray -> Aatchik gets +1/+1 counter and P1 loses 1 life.
    let spray = put_card(&mut s, &reg, 0, Zone::Hand(0), spray_cid);
    add_mana(&mut s, 0, ManaColor::Black, 1);
    let p1_life = s.player(1).life;
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == spray && targets.targets == vec![TargetChoice::Object(insect_tokens[0])]
        ),
        "cast Locust Spray on Insect token",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.get(aatchik_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);
    assert_eq!(s.player(1).life, p1_life - 1);
}

#[test]
fn collision_course_broodheart_engine_and_scrap_compactor() {
    let mut reg = CardRegistry::new();
    let cc_cid = arcana_cards::dft::collision_course::register(&mut reg);
    let brood_cid = arcana_cards::dft::broodheart_engine::register(&mut reg);
    let scrap_cid = arcana_cards::dft::scrap_compactor::register(&mut reg);
    let unit_cid = arcana_cards::dft::air_response_unit::register(&mut reg);
    let bauble_cid = arcana_cards::dft::grim_bauble::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);

    // 1. Collision Course: 1 Bear + 1 crewed Vehicle + 1 uncrewed Vehicle = 3 damage (NOT 4).
    let my_bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    let crewed_v = put_card(&mut s, &reg, 0, Zone::Battlefield, unit_cid);
    let _uncrewed_v = put_card(&mut s, &reg, 0, Zone::Battlefield, unit_cid);
    // Crew crewed_v with my_bear.
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::ActivateAbility { source, .. } if *source == crewed_v),
        "crew Vehicle",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.is_creature_now(crewed_v));
    let _ = my_bear;

    let opp_target = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    s.objects.get_mut(opp_target).unwrap().add_counters(CounterKind::PlusOnePlusOne, 3); // 5/5
    let cc = put_card(&mut s, &reg, 0, Zone::Hand(0), cc_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == cc
                    && modes == &vec![ModeChoice::new(vec![0])]
                    && targets.targets == vec![TargetChoice::Object(opp_target)]
        ),
        "cast Collision Course mode 0",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.get(opp_target).unwrap().damage_marked, 3, "must deal 3, not double-count crewed Vehicle");

    // 2. Broodheart Engine reanimates own Vehicle card from GY (refuses opp GY).
    let brood = put_card(&mut s, &reg, 0, Zone::Battlefield, brood_cid);
    let my_v_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), unit_cid);
    let opp_v_gy = put_card(&mut s, &reg, 1, Zone::Graveyard(1), unit_cid);
    add_mana(&mut s, 0, ManaColor::Black, 3);
    add_mana(&mut s, 0, ManaColor::Green, 1);
    assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
        a,
        Action::ActivateAbility { source, targets, .. }
            if *source == brood && targets.targets == vec![TargetChoice::Object(opp_v_gy)]
    )));
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, targets, .. }
                if *source == brood && targets.targets == vec![TargetChoice::Object(my_v_gy)]
        ),
        "reanimate own Vehicle with Broodheart Engine",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(
        s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.card_id == unit_cid && o.controller == 0).count(),
        3
    );

    // 3. Scrap Compactor destroys uncrewed Vehicle and refuses plain artifact.
    let scrap = put_card(&mut s, &reg, 0, Zone::Battlefield, scrap_cid);
    let opp_v = put_card(&mut s, &reg, 1, Zone::Battlefield, unit_cid);
    let opp_art = put_card(&mut s, &reg, 1, Zone::Battlefield, bauble_cid);
    add_mana(&mut s, 0, ManaColor::Colorless, 6);
    assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
        a,
        Action::ActivateAbility { source, targets, .. }
            if *source == scrap && targets.targets == vec![TargetChoice::Object(opp_art)]
    )));
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, targets, .. }
                if *source == scrap && targets.targets == vec![TargetChoice::Object(opp_v)]
        ),
        "destroy uncrewed Vehicle with Scrap Compactor",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.objects.get(opp_v).is_none_or(|o| o.zone != Zone::Battlefield));
}

#[test]
fn voyager_glidecar_voyage_home_and_detention_chariot() {
    let mut reg = CardRegistry::new();
    let glide_cid = arcana_cards::dft::voyager_glidecar::register(&mut reg);
    let voyage_cid = arcana_cards::dft::voyage_home::register(&mut reg);
    let chariot_cid = arcana_cards::dft::detention_chariot::register(&mut reg);
    let skycrash_cid = arcana_cards::dft::skycrash::register(&mut reg);
    let bauble_cid = arcana_cards::dft::grim_bauble::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);

    // 1. Voyager Glidecar: tap 3 other creatures -> artifact creature + Flying + +1/+1 counter.
    let glide = put_card(&mut s, &reg, 0, Zone::Battlefield, glide_cid);
    for _ in 0..3 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    }
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::ActivateAbility { source, ability_index, .. }
                if *source == glide && *ability_index == 0
        ),
        "activate Voyager Glidecar tap-3 ability",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.is_creature_now(glide));
    assert!(s.has_keyword(glide, &KeywordAbility::Flying));
    assert_eq!(s.objects.get(glide).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);

    // 2. Voyage Home ({5}{W}{U}) with 4 artifacts in play -> costs {1}{W}{U} (3 mana), draws 3 & gains 3.
    for _ in 0..3 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, bauble_cid); // + glide = 4 artifacts
    }
    for _ in 0..3 {
        put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
    }
    let voyage = put_card(&mut s, &reg, 0, Zone::Hand(0), voyage_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    let life_before = s.player(0).life;
    s = cast_and_resolve(s, &reg, voyage);
    assert_eq!(s.player(0).life, life_before + 3);
    assert_eq!(s.objects.objects_in_zone(Zone::Hand(0)).count(), 3);

    // 3. Detention Chariot exiles opponent's artifact until Chariot leaves, then returns it.
    let opp_art = put_card(&mut s, &reg, 1, Zone::Battlefield, bauble_cid);
    let chariot_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), chariot_cid);
    add_mana(&mut s, 0, ManaColor::White, 6);
    s = cast_and_resolve(s, &reg, chariot_hand);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(opp_art)]
        ),
        "target opp_art with Detention Chariot",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.objects.objects_in_zone(Zone::Battlefield).all(|o| o.id != opp_art));
    let chariot_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == chariot_cid)
        .unwrap()
        .id;

    let sky = put_card(&mut s, &reg, 0, Zone::Hand(0), skycrash_cid);
    add_mana(&mut s, 0, ManaColor::Red, 2);
    s = step_matching(
        s,
        &reg,
        |a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == sky && targets.targets == vec![TargetChoice::Object(chariot_bf)]
        ),
        "destroy Detention Chariot",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(
        s.objects
            .objects_in_zone(Zone::Battlefield)
            .any(|o| o.card_id == bauble_cid && o.controller == 1),
        "exiled artifact returned to opponent when Detention Chariot left"
    );
}
