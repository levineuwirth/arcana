// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 9 (`msh` — Marvel Super Heroes catch-up):
//! - Night Nurse, Healer of Heroes (proves allowlisted ETB returns a permanent card put into
//!   your graveyard this turn and refuses an older graveyard card)
//! - K'un-Lun Warrior (nested `OptionalPayment`: sacrifice artifact, decline-to-discard, or decline both)
//! - Super Intelligence (triggers on enchanted creature's controller's upkeep, not Aura controller's,
//!   and still draws for the original upkeep owner if the host changes control while on the stack)
//! - The Serpent Society (reads last-known deathtouch for granted/lost abilities and triggers once on simultaneous death)
//! - War Machine, Legacy of Iron & Captain America, Wings of Freedom (CR 107.1b negative P/T clamp + positive pump)
//! - Crossbones, Malicious Mercenary, Whiplash, Vengeful Engineer & Hawkeye's Bow (multiplayer `is_alive()` filter)
//! - Super Villain Lockup (Flash + tapped-opponent-only target + `ExileUntilSourceLeaves` release)
//! - Black Panther, Vanguard (nontoken Hero filter + both modal ETB trigger modes)
//! - Call Damage Control (`min_modes: 0` empty-GY cast + 2-mode Artifact & Land graveyard return)
//! - Thor Odinson (double prowess grants +2/+2 from one noncreature spell)
//! - H.E.R.B.I.E. Scout Unit (ETB draws a card then puts a land from hand onto the battlefield tapped)

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, CombatState, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::engine;
use arcana_core::events::MoveCause;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

fn setup_phase_n(num_players: u8, active: PlayerId, phase: Phase, step: Step) -> GameState {
    let mut s = GameState::new(num_players, 42);
    s.turn.active_player = active;
    s.turn.phase = phase;
    s.turn.step = step;
    s.priority.give_to(active);
    s
}

fn setup_main_phase(active: PlayerId) -> GameState {
    setup_phase_n(2, active, Phase::PreCombatMain, Step::Main)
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
    card_id: CardId,
) -> ObjectId {
    let id = s.allocate_object_id();
    let def = reg.get(card_id).expect("registered card");
    let obj = GameObject::new(id, owner, zone, card_id, def.initial_characteristics().clone());
    s.objects.insert(obj);
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    } else if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

fn step_matching(
    s: GameState,
    reg: &CardRegistry,
    pred: impl Fn(&Action) -> bool,
    label: &str,
) -> GameState {
    let act = legal_actions(&s, reg)
        .into_iter()
        .find(|a| pred(a))
        .unwrap_or_else(|| {
            panic!(
                "missing legal action `{label}`; pending_choice={:?}, step={:?}, legal={:?}",
                s.pending_choice.as_ref().map(|c| &c.kind),
                s.turn.step,
                legal_actions(&s, reg)
            )
        });
    let (ns, _) = engine::step(s, act, reg);
    ns
}

fn pass_once(s: GameState, reg: &CardRegistry) -> GameState {
    let (ns, _) = engine::step(s, Action::PassPriority, reg);
    ns
}

fn pass_both(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..2 {
        s = pass_once(s, reg);
    }
    s
}

fn pass_until_choice_or_stack_empty(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..40 {
        if s.pending_choice.is_some() || s.stack_size() == 0 {
            break;
        }
        s = pass_once(s, reg);
    }
    s
}

fn answer_optional_cost(s: GameState, reg: &CardRegistry, pay: bool) -> GameState {
    step_matching(
        s,
        reg,
        |a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::OptionalCost { pay: p },
                    ..
                } if *p == pay
            )
        },
        "OptionalCost",
    )
}

fn answer_target_obj(s: GameState, reg: &CardRegistry, target: ObjectId) -> GameState {
    step_matching(
        s,
        reg,
        |a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(target)]
            )
        },
        "ChooseTargets(obj)",
    )
}

fn answer_pick_card(s: GameState, reg: &CardRegistry, card: ObjectId) -> GameState {
    step_matching(
        s,
        reg,
        |a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked },
                    ..
                } if picked == &vec![card]
            )
        },
        "PickCards(1)",
    )
}

fn answer_trigger_mode(s: GameState, reg: &CardRegistry, mode: usize) -> GameState {
    step_matching(
        s,
        reg,
        |a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTriggerMode { mode: m },
                    ..
                } if *m == mode
            )
        },
        "ChooseTriggerMode",
    )
}

#[test]
fn night_nurse_returns_permanent_put_into_graveyard_this_turn_only() {
    let mut reg = CardRegistry::new();
    let nurse_cid = arcana_cards::msh::night_nurse_healer_of_heroes::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let relic_cid = arcana_cards::msh::arc_reactor::register(&mut reg);

    let mut s = setup_main_phase(0);
    // Older permanent card already in graveyard (no ZoneChange this turn).
    let old_bear = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_cid);
    // Permanent card moved into graveyard THIS turn.
    let bf_relic = put_card(&mut s, &reg, 0, Zone::Battlefield, relic_cid);
    let new_relic_gy = s
        .move_object_to_zone(bf_relic, Zone::Graveyard(0), MoveCause::SpellResolution)
        .expect("moved to graveyard");

    let nurse = put_card(&mut s, &reg, 0, Zone::Hand(0), nurse_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == nurse),
        "cast Night Nurse",
    );
    s = pass_both(s, &reg);

    // ETB trigger asks to target a permanent card put into graveyard this turn.
    let pc = s.pending_choice.as_ref().expect("ETB target choice");
    assert!(matches!(pc.kind, ChoiceKind::ChooseTargets { .. }));
    let legal = legal_actions(&s, &reg);
    let can_target_new = legal.iter().any(|a| {
        matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(new_relic_gy)]
        )
    });
    let can_target_old = legal.iter().any(|a| {
        matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(old_bear)]
        )
    });
    assert!(can_target_new, "should target permanent put into GY this turn");
    assert!(!can_target_old, "must NOT target older GY permanent");

    s = answer_target_obj(s, &reg, new_relic_gy);
    s = pass_until_choice_or_stack_empty(s, &reg);

    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 1);
    assert!(s.objects.get(old_bear).is_some_and(|o| o.zone == Zone::Graveyard(0)));
}

#[test]
fn kun_lun_warrior_nested_optional_payment_all_branches() {
    let mut reg = CardRegistry::new();
    let warrior_cid = arcana_cards::msh::k_un_lun_warrior::register(&mut reg);
    let art_cid = arcana_cards::msh::arc_reactor::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // Branch A: sacrifice artifact -> draw 1.
    {
        let mut s = setup_main_phase(0);
        let art = put_card(&mut s, &reg, 0, Zone::Battlefield, art_cid);
        let in_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), bear_cid);
        let _lib = put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
        let warrior = put_card(&mut s, &reg, 0, Zone::Hand(0), warrior_cid);
        add_mana(&mut s, 0, ManaColor::Red, 2);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == warrior),
            "cast K'un-Lun Warrior",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);

        s = answer_optional_cost(s, &reg, true);
        if s.pending_choice.is_some() {
            s = answer_pick_card(s, &reg, art);
        }
        assert!(s.objects.get(art).is_none(), "artifact was sacrificed");
        assert!(s.objects.get(in_hand).is_some_and(|o| o.zone == Zone::Hand(0)));
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 2, "drew 1 card");
    }

    // Branch B: decline sacrifice artifact -> accept discard -> draw 1 (artifact stays).
    {
        let mut s = setup_main_phase(0);
        let art = put_card(&mut s, &reg, 0, Zone::Battlefield, art_cid);
        let discardable = put_card(&mut s, &reg, 0, Zone::Hand(0), bear_cid);
        let _lib = put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
        let warrior = put_card(&mut s, &reg, 0, Zone::Hand(0), warrior_cid);
        add_mana(&mut s, 0, ManaColor::Red, 2);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == warrior),
            "cast K'un-Lun Warrior",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);

        s = answer_optional_cost(s, &reg, false);
        s = answer_optional_cost(s, &reg, true);
        if s.pending_choice.is_some() {
            s = answer_pick_card(s, &reg, discardable);
        }
        assert!(s.objects.get(art).is_some_and(|o| o.zone == Zone::Battlefield));
        assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 1, "discarded 1");
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "drew replacement card");
    }

    // Branch C: no artifact on battlefield -> Sacrifice(Artifact) can only be declined,
    // then Discard(1) is offered -> decline -> draw 0.
    {
        let mut s = setup_main_phase(0);
        let _in_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), bear_cid);
        let _lib = put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
        let warrior = put_card(&mut s, &reg, 0, Zone::Hand(0), warrior_cid);
        add_mana(&mut s, 0, ManaColor::Red, 2);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == warrior),
            "cast K'un-Lun Warrior",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);

        // No artifact to sacrifice -> pay: true must NOT be legal.
        assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::OptionalCost { pay: true },
                ..
            }
        )));
        s = answer_optional_cost(s, &reg, false); // decline unpayable artifact sacrifice
        // Now Discard(1) is offered (both pay: true and pay: false are legal).
        assert!(legal_actions(&s, &reg).iter().any(|a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::OptionalCost { pay: true },
                ..
            }
        )));
        s = answer_optional_cost(s, &reg, false); // decline discard
        assert!(s.pending_choice.is_none());
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "no draw on decline");
        assert_eq!(s.objects.count_in_zone(Zone::Library(0)), 1);
    }
}

#[test]
fn super_intelligence_draws_on_enchanted_creatures_controllers_upkeep() {
    let mut reg = CardRegistry::new();
    let si_cid = arcana_cards::msh::super_intelligence::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // Start in P0's End step so advancing passes into P1's Untap -> P1's Upkeep,
    // then advance again into P0's Upkeep.
    let mut s = setup_phase_n(2, 0, Phase::Ending, Step::End);
    let _p0_lib1 = put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
    let _p0_lib2 = put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
    let _p1_lib1 = put_card(&mut s, &reg, 1, Zone::Library(1), bear_cid);
    let _p1_lib2 = put_card(&mut s, &reg, 1, Zone::Library(1), bear_cid);
    let p1_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let aura = put_card(&mut s, &reg, 0, Zone::Battlefield, si_cid);
    s.objects.get_mut(aura).unwrap().attached_to = Some(p1_bear);
    s.objects.get_mut(p1_bear).unwrap().attachments.push(aura);

    // Advance from P0 End -> P1 Upkeep.
    for _ in 0..10 {
        if s.turn.active_player == 1 && s.turn.step == Step::Upkeep {
            break;
        }
        s = pass_once(s, &reg);
    }
    assert_eq!(s.turn.active_player, 1);
    assert_eq!(s.turn.step, Step::Upkeep);
    assert_eq!(s.stack_size(), 1, "must trigger on enchanted creature controller's upkeep");
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 1, "P1 drew 1 card on P1's upkeep");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0, "P0 drew 0 cards");

    // Advance from P1 Upkeep all the way to P0's next Upkeep: must NOT trigger!
    for _ in 0..40 {
        if s.turn.active_player == 0 && s.turn.step == Step::Upkeep {
            break;
        }
        let legal = legal_actions(&s, &reg);
        if let Some(decl) = legal.into_iter().find(|a| {
            matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())
        }) {
            let (ns, _) = engine::step(s, decl, &reg);
            s = ns;
        } else {
            s = pass_once(s, &reg);
        }
    }
    assert_eq!(s.turn.active_player, 0);
    assert_eq!(s.turn.step, Step::Upkeep);
    assert_eq!(s.stack_size(), 0, "must NOT trigger on Aura controller's upkeep");
}

#[test]
fn war_machine_clamps_negative_power_and_captain_america_pumps_other_heroes() {
    let mut reg = CardRegistry::new();
    let wm_cid = arcana_cards::msh::war_machine_legacy_of_iron::register(&mut reg);
    let cap_cid = arcana_cards::msh::captain_america_wings_of_freedom::register(&mut reg);
    let hero_cid = arcana_cards::msh::agent_of_atlas::register(&mut reg);

    // Part 1: War Machine (1/3) shrunk by -3/0 to -2/3 -> CR 107.1b clamps X to 0 (no shrink).
    {
        let mut s = setup_main_phase(0);
        let wm = put_card(&mut s, &reg, 0, Zone::Battlefield, wm_cid);
        let ally = put_card(&mut s, &reg, 0, Zone::Battlefield, hero_cid); // 2/2
        Effect::Pump {
            target: wm,
            power: -3,
            toughness: 0,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        }
        .execute(&mut s);
        assert_eq!(s.computed_power(wm), Some(-2));

        // Pass through PreCombatMain -> Beginning of Combat.
        s = pass_both(s, &reg);
        assert_eq!(s.turn.phase, Phase::Combat);
        s = answer_target_obj(s, &reg, ally);
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(
            s.computed_power(ally),
            Some(2),
            "CR 107.1b: negative X must clamp to 0, not shrink ally"
        );
    }

    // Part 2: Captain America, Wings of Freedom (3/1 with +0/+2 = toughness 3) attacks alongside Hero.
    {
        let mut s = setup_phase_n(2, 0, Phase::Combat, Step::DeclareAttackers);
        s.combat = Some(CombatState::new());
        s.combat.as_mut().unwrap().phase = arcana_core::combat::CombatPhase::DeclareAttackers;
        let cap = put_card(&mut s, &reg, 0, Zone::Battlefield, cap_cid);
        let ally_hero = put_card(&mut s, &reg, 0, Zone::Battlefield, hero_cid); // 2/2 Hero
        Effect::Pump {
            target: cap,
            power: 0,
            toughness: 2,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        }
        .execute(&mut s);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::DeclareAttackers { attackers }
                    if attackers == &vec![AttackerDeclaration {
                        attacker: cap,
                        defending: DefendingEntity::Player(1),
                    }]
                )
            },
            "declare Captain America attacking",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.computed_power(ally_hero), Some(5));
        assert_eq!(s.computed_toughness(ally_hero), Some(5));
        // Captain America does NOT pump himself ("each other Hero").
        assert_eq!(s.computed_power(cap), Some(3));
        assert_eq!(s.computed_toughness(cap), Some(3));
    }
}

#[test]
fn crossbones_whiplash_and_hawkeyes_bow_skip_dead_opponents_in_multiplayer() {
    let mut reg = CardRegistry::new();
    let cb_cid = arcana_cards::msh::crossbones_malicious_mercenary::register(&mut reg);
    let villain_cid = arcana_cards::msh::agents_of_hydra::register(&mut reg);
    let whip_cid = arcana_cards::msh::whiplash_vengeful_engineer::register(&mut reg);
    let bow_cid = arcana_cards::msh::hawkeye_s_bow::register(&mut reg);

    // 3-player game: P0 alive, P1 alive (20 life), P2 already lost (life = 5, has_lost = true).
    let mut s = setup_phase_n(3, 0, Phase::PreCombatMain, Step::Main);
    s.player_mut(2).life = 5;
    s.player_mut(2).has_lost = true;

    let cb = put_card(&mut s, &reg, 0, Zone::Battlefield, cb_cid);
    let villain = put_card(&mut s, &reg, 0, Zone::Hand(0), villain_cid);
    add_mana(&mut s, 0, ManaColor::Black, 2);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == villain),
        "cast Agents of HYDRA",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    assert_eq!(
        s.objects
            .get(cb)
            .unwrap()
            .counters
            .get(&CounterKind::PlusOnePlusOne)
            .copied()
            .unwrap_or(0),
        1
    );
    assert_eq!(s.player(1).life, 18, "living opponent took 2 damage");
    assert_eq!(s.player(2).life, 5, "dead opponent skipped");

    // Equip Whiplash with Hawkeye's Bow and attack P1: both triggers skip dead P2!
    let whip = put_card(&mut s, &reg, 0, Zone::Battlefield, whip_cid);
    let bow = put_card(&mut s, &reg, 0, Zone::Battlefield, bow_cid);
    s.objects.get_mut(bow).unwrap().attached_to = Some(whip);
    s.objects.get_mut(whip).unwrap().attachments.push(bow);
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::DeclareAttackers;
    s.combat = Some(CombatState::new());
    s.combat.as_mut().unwrap().phase = arcana_core::combat::CombatPhase::DeclareAttackers;
    s.priority.give_to(0);

    s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::DeclareAttackers { attackers }
                if attackers == &vec![AttackerDeclaration {
                    attacker: whip,
                    defending: DefendingEntity::Player(1),
                }]
            )
        },
        "declare Whiplash attacking",
    );
    let first = Catchup::new(false).missing(&s).expect("asked for the order of the two");
    s = engine::step(s, first, &reg).0;
    s = pass_until_choice_or_stack_empty(s, &reg);
    // Whiplash drain: P1 loses 1, P0 gains 1; Hawkeye's Bow ping: P1 takes 1. Dead P2 stays at 5.
    assert_eq!(s.player(0).life, 21, "P0 gained 1 from Whiplash");
    assert_eq!(s.player(1).life, 16, "P1 lost 1 (Whiplash) + took 1 (Bow)");
    assert_eq!(s.player(2).life, 5, "dead P2 untouched by Whiplash and Bow");
}

#[test]
fn super_villain_lockup_exiles_tapped_opponent_creature_until_it_leaves() {
    let mut reg = CardRegistry::new();
    let lockup_cid = arcana_cards::msh::super_villain_lockup::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    let mut s = setup_main_phase(0);
    let untapped_foe = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let tapped_foe = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    s.objects.get_mut(tapped_foe).unwrap().status.tapped = true;

    let lockup = put_card(&mut s, &reg, 0, Zone::Hand(0), lockup_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == lockup),
        "cast Super Villain Lockup",
    );
    s = pass_both(s, &reg);

    let legal = legal_actions(&s, &reg);
    assert!(legal.iter().any(|a| matches!(
        a,
        Action::SubmitResolutionChoice {
            response: ChoiceResponse::ChooseTargets { selection },
            ..
        } if selection.targets == vec![TargetChoice::Object(tapped_foe)]
    )));
    assert!(!legal.iter().any(|a| matches!(
        a,
        Action::SubmitResolutionChoice {
            response: ChoiceResponse::ChooseTargets { selection },
            ..
        } if selection.targets == vec![TargetChoice::Object(untapped_foe)]
    )));

    s = answer_target_obj(s, &reg, tapped_foe);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 1);

    // Destroy Super Villain Lockup -> exiled creature returns to battlefield under P1's control.
    let lockup_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == lockup_cid)
        .expect("lockup on battlefield")
        .id;
    s.move_object_to_zone(lockup_bf, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 0);
    let p1_bears = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == 1 && o.card_id == bear_cid)
        .count();
    assert_eq!(p1_bears, 2, "exiled creature returned to P1's battlefield");
}

#[test]
fn black_panther_vanguard_modal_etb_trigger_and_nontoken_filter() {
    let mut reg = CardRegistry::new();
    let bp_cid = arcana_cards::msh::black_panther_vanguard::register(&mut reg);
    let hero_cid = arcana_cards::msh::agent_of_atlas::register(&mut reg);

    // A token Hero entering via a real spell must NOT trigger Black Panther.
    let make_hero_cid = {
        let name = reg.interner_mut().intern("Make Hero Token");
        let chars = Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
            colors: ColorSet::white(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        };
        fn make_hero(_s: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
            let hero_sym = reg.interner().lookup("Hero").unwrap();
            let mut st = SubtypeSet::default();
            st.0.insert(hero_sym);
            vec![Effect::CreateToken {
                controller: entry.controller,
                token: TokenDefinition {
                    name: hero_sym,
                    colors: ColorSet::white(),
                    types: TypeLine::CREATURE.into(),
                    subtypes: st,
                    power: Some(PtValue::Fixed(1)),
                    toughness: Some(PtValue::Fixed(1)),
                    keywords: vec![],
                    abilities: vec![],
                },
            }]
        }
        reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Create a 1/1 white Hero creature token.".into(),
            target_requirements: vec![],
            modal: None,
            effect: make_hero,
        }))
    };

    let mut s = setup_main_phase(0);
    let bp = put_card(&mut s, &reg, 0, Zone::Battlefield, bp_cid);

    let tok_spell = put_card(&mut s, &reg, 0, Zone::Hand(0), make_hero_cid);
    add_mana(&mut s, 0, ManaColor::White, 1);
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == tok_spell),
        "cast Make Hero Token",
    );
    s = pass_both(s, &reg);
    assert!(s.pending_choice.is_none(), "token Hero must not prompt Black Panther mode choice");
    assert_eq!(s.stack_size(), 0, "token Hero must not trigger Black Panther");

    // Cast first nontoken Hero -> choose Mode 0 (create 1/1 white Soldier).
    let hero1 = put_card(&mut s, &reg, 0, Zone::Hand(0), hero_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == hero1),
        "cast Hero 1",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    s = answer_trigger_mode(s, &reg, 0);
    s = pass_until_choice_or_stack_empty(s, &reg);
    let tokens = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && o.controller == 0)
        .count();
    assert_eq!(tokens, 2, "original Hero token + 1 new Soldier token");

    // Cast second nontoken Hero -> choose Mode 1 (+1/+1 to all creatures you control).
    let hero2 = put_card(&mut s, &reg, 0, Zone::Hand(0), hero_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == hero2),
        "cast Hero 2",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    s = answer_trigger_mode(s, &reg, 1);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.computed_power(bp), Some(5));
    assert_eq!(s.computed_toughness(bp), Some(5));
}

#[test]
fn call_damage_control_returns_two_types_and_allows_zero_modes() {
    let mut reg = CardRegistry::new();
    let cdc_cid = arcana_cards::msh::call_damage_control::register(&mut reg);
    let art_cid = arcana_cards::msh::arc_reactor::register(&mut reg);
    let land_cid = arcana_cards::lea::forest::register(&mut reg);

    // Case 1: empty graveyard -> can cast with 0 modes.
    {
        let mut s = setup_main_phase(0);
        let cdc = put_card(&mut s, &reg, 0, Zone::Hand(0), cdc_cid);
        add_mana(&mut s, 0, ManaColor::Green, 2);
        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, modes, .. }
                    if *object_id == cdc
                        && modes.first().is_none_or(|m| m.mode_indices.is_empty())
                )
            },
            "cast Call Damage Control with 0 modes",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0);
    }

    // Case 2: artifact + land in GY -> pick modes [0, 3], both return to hand.
    {
        let mut s = setup_main_phase(0);
        let art = put_card(&mut s, &reg, 0, Zone::Graveyard(0), art_cid);
        let land = put_card(&mut s, &reg, 0, Zone::Graveyard(0), land_cid);
        let cdc = put_card(&mut s, &reg, 0, Zone::Hand(0), cdc_cid);
        add_mana(&mut s, 0, ManaColor::Green, 2);
        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, modes, targets, .. }
                    if *object_id == cdc
                        && modes.first().is_some_and(|m| m.mode_indices == vec![0, 3])
                        && targets.targets == vec![TargetChoice::Object(art), TargetChoice::Object(land)]
                )
            },
            "cast Call Damage Control targeting artifact + land",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 2, "returned both artifact and land");
    }
}

#[test]
fn thor_odinson_double_prowess_grants_plus_two_plus_two() {
    let mut reg = CardRegistry::new();
    let thor_cid = arcana_cards::msh::thor_odinson::register(&mut reg);
    let spell_cid = arcana_cards::msh::vision_of_love::register(&mut reg);

    let mut s = setup_main_phase(0);
    let thor = put_card(&mut s, &reg, 0, Zone::Battlefield, thor_cid);
    let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), spell_cid);
    add_mana(&mut s, 0, ManaColor::Red, 2);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell),
        "cast Vision of Love",
    );
    // Each instance of prowess is a trigger on the stack above Vision of Love
    // (CR 702.108b, A1.5dv); nothing is pumped until they resolve.
    assert_eq!(s.computed_power(thor), Some(4), "not pumped while the triggers wait");
    assert_eq!(s.computed_toughness(thor), Some(4), "not pumped while the triggers wait");
    assert_eq!(s.stack_size(), 3, "spell + two prowess triggers on stack");
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.computed_power(thor), Some(6), "4 + 2 prowess total");
    assert_eq!(s.computed_toughness(thor), Some(6), "4 + 2 prowess total");
}

#[test]
fn herbie_scout_unit_draws_and_puts_land_tapped() {
    let mut reg = CardRegistry::new();
    let herbie_cid = arcana_cards::msh::h_e_r_b_i_e_scout_unit::register(&mut reg);
    let forest_cid = arcana_cards::lea::forest::register(&mut reg);

    let mut s = setup_main_phase(0);
    let _top_forest = put_card(&mut s, &reg, 0, Zone::Library(0), forest_cid);
    let herbie = put_card(&mut s, &reg, 0, Zone::Hand(0), herbie_cid);
    add_mana(&mut s, 0, ManaColor::Green, 4);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == herbie),
        "cast H.E.R.B.I.E. Scout Unit",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    let forest_in_hand = s
        .objects
        .objects_in_zone(Zone::Hand(0))
        .find(|o| o.card_id == forest_cid)
        .expect("drew Forest")
        .id;
    s = answer_pick_card(s, &reg, forest_in_hand);

    let bf_forest = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == forest_cid)
        .expect("Forest entered battlefield");
    assert!(bf_forest.is_tapped(), "Forest must enter tapped");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0);
}

#[test]
fn super_intelligence_draws_for_upkeep_owner_even_if_host_changes_control() {
    let mut reg = CardRegistry::new();
    let si_cid = arcana_cards::msh::super_intelligence::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    let mut s = setup_phase_n(2, 0, Phase::Ending, Step::End);
    let _p0_lib = put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
    let _p1_lib = put_card(&mut s, &reg, 1, Zone::Library(1), bear_cid);
    let p1_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let aura = put_card(&mut s, &reg, 0, Zone::Battlefield, si_cid);
    s.objects.get_mut(aura).unwrap().attached_to = Some(p1_bear);
    s.objects.get_mut(p1_bear).unwrap().attachments.push(aura);

    // Advance from P0 End -> P1 Upkeep: Super Intelligence triggers for P1.
    for _ in 0..10 {
        if s.turn.active_player == 1 && s.turn.step == Step::Upkeep {
            break;
        }
        s = pass_once(s, &reg);
    }
    assert_eq!(s.turn.active_player, 1);
    assert_eq!(s.turn.step, Step::Upkeep);
    assert_eq!(s.stack_size(), 1, "Super Intelligence triggered on P1's upkeep");

    // With the trigger on the stack, P0 gains control of the enchanted creature.
    s.objects.get_mut(p1_bear).unwrap().controller = 0;
    assert_eq!(s.objects.get(p1_bear).unwrap().controller, 0);

    // Resolve the trigger: "that player" was fixed at trigger time as P1, not P0.
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 1, "P1 must still draw 1");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0, "P0 must draw 0");
}

#[test]
fn the_serpent_society_uses_last_known_deathtouch_and_handles_simultaneous_death() {
    let mut reg = CardRegistry::new();
    let serpent_cid = arcana_cards::msh::the_serpent_society::register(&mut reg);
    let crossbones_cid = arcana_cards::msh::crossbones_malicious_mercenary::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // Helper sorcery: destroy all creatures controlled by player 0.
    let destroy_own_cid = {
        let name = reg.interner_mut().intern("Destroy Own Creatures");
        let chars = Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
            colors: ColorSet::black(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        };
        fn destroy_own(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
            let targets = arcana_core::script::ids_matching(
                state,
                &arcana_core::targets::ObjectFilter::creature()
                    .controlled_by(arcana_core::targets::ControllerConstraint::You),
                entry.controller,
            );
            targets
                .into_iter()
                .map(|target| Effect::DestroyPermanent { target })
                .collect()
        }
        reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Destroy all creatures you control.".into(),
            target_requirements: vec![],
            modal: None,
            effect: destroy_own,
        }))
    };

    // Helper sorcery: destroy target creature.
    let doom_cid = {
        let name = reg.interner_mut().intern("Destroy Target Creature");
        let chars = Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
            colors: ColorSet::black(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        };
        fn destroy_one(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
            let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
                return Vec::new();
            };
            vec![Effect::DestroyPermanent { target: *id }]
        }
        reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Destroy target creature.".into(),
            target_requirements: vec![arcana_core::targets::TargetRequirement::target_creature()],
            modal: None,
            effect: destroy_one,
        }))
    };

    // Case A: vanilla bear granted deathtouch dies -> DOES trigger Serpent Society.
    {
        let mut s = setup_main_phase(0);
        let _serpent = put_card(&mut s, &reg, 0, Zone::Battlefield, serpent_cid);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        Effect::Pump {
            target: bear,
            power: 0,
            toughness: 0,
            duration: Duration::EndOfTurn,
            keywords: vec![KeywordAbility::Deathtouch],
        }
        .execute(&mut s);

        let kill = put_card(&mut s, &reg, 0, Zone::Hand(0), doom_cid);
        add_mana(&mut s, 0, ManaColor::Black, 1);
        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == kill && targets.targets == vec![TargetChoice::Object(bear)]
                )
            },
            "cast kill on granted-deathtouch bear",
        );
        s = pass_both(s, &reg);
        assert_eq!(s.stack_size(), 1, "granted-deathtouch death must trigger Serpent Society");
        s = pass_until_choice_or_stack_empty(s, &reg);
        if s.pending_choice.is_some() {
            s = answer_pick_card(s, &reg, opp_bear);
        }
        assert!(
            s.objects.get(opp_bear).is_none(),
            "opponent sacrificed nontoken creature on granted-deathtouch death"
        );
    }

    // Case B: printed-deathtouch creature that lost all abilities dies -> must NOT trigger.
    {
        let mut s = setup_main_phase(0);
        let _serpent = put_card(&mut s, &reg, 0, Zone::Battlefield, serpent_cid);
        let cb = put_card(&mut s, &reg, 0, Zone::Battlefield, crossbones_cid);
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::lose_all_abilities(
                NULL_OBJECT_ID,
                cb,
                Duration::EndOfTurn,
            ),
        }
        .execute(&mut s);
        assert!(!s.has_keyword(cb, &KeywordAbility::Deathtouch));

        let kill = put_card(&mut s, &reg, 0, Zone::Hand(0), doom_cid);
        add_mana(&mut s, 0, ManaColor::Black, 1);
        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == kill && targets.targets == vec![TargetChoice::Object(cb)]
                )
            },
            "cast kill on ability-stripped Crossbones",
        );
        s = pass_both(s, &reg);
        assert_eq!(
            s.stack_size(),
            0,
            "creature that lost deathtouch must NOT trigger Serpent Society"
        );
        assert!(s.objects.get(opp_bear).is_some_and(|o| o.zone == Zone::Battlefield));
    }

    // Case C: simultaneous death (Serpent Society + another deathtouch creature die together)
    // -> triggers ONCE (for the other creature, NOT for Serpent Society itself; CR 603.10a).
    {
        let mut s = setup_main_phase(0);
        let _serpent = put_card(&mut s, &reg, 0, Zone::Battlefield, serpent_cid);
        let _cb = put_card(&mut s, &reg, 0, Zone::Battlefield, crossbones_cid);
        let opp_bear1 = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let opp_bear2 = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);

        let wipe = put_card(&mut s, &reg, 0, Zone::Hand(0), destroy_own_cid);
        add_mana(&mut s, 0, ManaColor::Black, 1);
        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == wipe),
            "cast simultaneous own-creature wipe",
        );
        s = pass_both(s, &reg);
        assert_eq!(
            s.stack_size(),
            1,
            "CR 603.10a: simultaneous death must trigger Serpent Society once (not for itself)"
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        if s.pending_choice.is_some() {
            s = answer_pick_card(s, &reg, opp_bear1);
        }
        assert!(s.objects.get(opp_bear1).is_none(), "opponent sacrificed 1 creature");
        assert!(
            s.objects.get(opp_bear2).is_some_and(|o| o.zone == Zone::Battlefield),
            "opponent kept 2nd creature (only 1 trigger fired)"
        );
    }
}
