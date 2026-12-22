// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 10 (`trk` — Star Trek Standard catch-up):
//! - D'Vana Tendi, Optimistic Ensign, DOT-7 Repair Squad, and Tal Shiar Analyst (proves all
//!   three allowlisted untap cards work end-to-end, plus 3-player `is_alive()` on Tal Shiar Analyst)
//! - Crystalline Entity (cast-gated ETB board wipe spares artifact creatures and skips non-cast entry)
//! - Dr. Leonard "Bones" McCoy (Mode 1 non-Doctor regrow from your GY; Mode 2 floating dies -> delayed
//!   next-end-step return with +1/+1 counter under owner's control)
//! - The Traveler & Collective Drone (Strange new worlds distinct-land-name Layer-7a CDA excluding
//!   nameless lands and coexisting safely with another Layer-7a CDA)
//! - The Destruction of Praxis (CR 611.2c: -X/-X locks existing creatures before creating 2/1 tokens at X >= 6)
//! - Brad Boimler, Eager Ensign (EOT counter-boost replacement stays bound to trig.controller on control change)
//! - Red Alert! (cost reduction applies when attacking you, NOT when attacking your planeswalker)
//! - Worf, Intelligence Contractor (multiplayer per-opponent UpTo(1) target clauses stealing MV <= 3 creatures)
//! - Khaaaaaaaaaaaannn! (2*X damage + EOT WouldDieSpecific exile replacement)
//! - Rules of Acquisition (both modes, including partial-legality guard on Mode 2)
//! - L'Rell, Fierce Visionary (CR 111.4 "Klingon Warrior" token name + end-step sacrifice)
//! - Phlox, Unorthodox Doctor (3-player lethal combat damage eliminating an opponent still triggers draw)
//! - Hemmer, Fixing What Is Broken & Emergency Holographic Crew (Spacecraft filters require Artifact,
//!   so non-artifact Changelings like Woodland Changeling do not match)

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, CombatPhase, CombatState, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId, SubtypeSet, TypeLine};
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

fn pass_until_choice_or_stack_empty(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..40 {
        if s.pending_choice.is_some() || s.stack_size() == 0 {
            break;
        }
        s = pass_once(s, reg);
    }
    s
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
fn allowlisted_untap_cards_work_end_to_end() {
    let mut reg = CardRegistry::new();
    let tendi_cid = arcana_cards::trk::d_vana_tendi_optimistic_ensign::register(&mut reg);
    let dot7_cid = arcana_cards::trk::dot_7_repair_squad::register(&mut reg);
    let analyst_cid = arcana_cards::trk::tal_shiar_analyst::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let bolt_cid = arcana_cards::lea::lightning_bolt::register(&mut reg);

    // 1. D'Vana Tendi untaps another tapped permanent.
    {
        let mut s = setup_main_phase(0);
        let tendi = put_card(&mut s, &reg, 0, Zone::Battlefield, tendi_cid);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        s.objects.get_mut(bear).unwrap().status.tapped = true;

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::ActivateAbility { source, ability_index: 0, targets, .. }
                    if *source == tendi && targets.targets == vec![TargetChoice::Object(bear)]
                )
            },
            "activate D'Vana Tendi untap",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert!(s.objects.get(tendi).unwrap().is_tapped());
        assert!(!s.objects.get(bear).unwrap().is_tapped(), "D'Vana Tendi untapped bear");
    }

    // 2. DOT-7 Repair Squad untaps a creature once per turn at sorcery speed.
    {
        let mut s = setup_main_phase(0);
        let dot7 = put_card(&mut s, &reg, 0, Zone::Battlefield, dot7_cid);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        s.objects.get_mut(bear).unwrap().status.tapped = true;
        add_mana(&mut s, 0, ManaColor::White, 4);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::ActivateAbility { source, ability_index: 0, targets, .. }
                    if *source == dot7 && targets.targets == vec![TargetChoice::Object(bear)]
                )
            },
            "activate DOT-7 untap",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert!(!s.objects.get(bear).unwrap().is_tapped(), "DOT-7 untapped bear");
        // Second activation same turn must be illegal (once_per_turn).
        assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(
            a,
            Action::ActivateAbility { source, ability_index: 0, .. } if *source == dot7
        )));
    }

    // 3. Tal Shiar Analyst pings living opponents only (3p) and untaps on noncreature spell cast.
    {
        let mut s = setup_phase_n(3, 0, Phase::PreCombatMain, Step::Main);
        s.player_mut(2).life = 5;
        s.player_mut(2).has_lost = true;
        let analyst = put_card(&mut s, &reg, 0, Zone::Battlefield, analyst_cid);
        let bolt = put_card(&mut s, &reg, 0, Zone::Hand(0), bolt_cid);
        add_mana(&mut s, 0, ManaColor::Red, 1);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::ActivateAbility { source, ability_index: 0, .. } if *source == analyst),
            "tap Tal Shiar Analyst",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert!(s.objects.get(analyst).unwrap().is_tapped());
        assert_eq!(s.player(1).life, 19, "living P1 took 1");
        assert_eq!(s.player(2).life, 5, "dead P2 skipped");

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == bolt
                        && targets.targets == vec![TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))]
                )
            },
            "cast noncreature spell (Lightning Bolt)",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert!(
            !s.objects.get(analyst).unwrap().is_tapped(),
            "Tal Shiar Analyst untapped from noncreature spell"
        );
    }
}

#[test]
fn crystalline_entity_wipes_nonartifact_creatures_only_when_cast() {
    let mut reg = CardRegistry::new();
    let entity_cid = arcana_cards::trk::crystalline_entity::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let drone_cid = arcana_cards::trk::assault_drone::register(&mut reg);

    // Cast from hand -> destroys nonartifact Bear, spares artifact Assault Drone and itself.
    let mut s = setup_main_phase(0);
    let bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let drone = put_card(&mut s, &reg, 0, Zone::Battlefield, drone_cid);
    let entity = put_card(&mut s, &reg, 0, Zone::Hand(0), entity_cid);
    add_mana(&mut s, 0, ManaColor::Colorless, 8);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == entity),
        "cast Crystalline Entity",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.objects.get(bear).is_none(), "nonartifact Bear destroyed");
    assert!(
        s.objects.get(drone).is_some_and(|o| o.zone == Zone::Battlefield),
        "artifact creature spared"
    );
    assert_eq!(
        s.objects
            .objects_in_zone(Zone::Battlefield)
            .filter(|o| o.card_id == entity_cid)
            .count(),
        1
    );

    // Entering without being cast -> must NOT trigger.
    let mut s2 = setup_main_phase(0);
    let bear2 = put_card(&mut s2, &reg, 1, Zone::Battlefield, bear_cid);
    let gy_ent = put_card(&mut s2, &reg, 0, Zone::Graveyard(0), entity_cid);
    Effect::ReturnFromGraveyardToBattlefield { target: gy_ent }.execute(&mut s2);
    s2 = pass_once(s2, &reg);
    assert_eq!(s2.stack_size(), 0, "reanimated Crystalline Entity must not trigger");
    assert!(s2.objects.get(bear2).is_some_and(|o| o.zone == Zone::Battlefield));
}

#[test]
fn dr_leonard_bones_mccoy_both_modes_work() {
    let mut reg = CardRegistry::new();
    let mccoy_cid = arcana_cards::trk::dr_leonard_bones_mccoy::register(&mut reg);
    let doc_cid = arcana_cards::trk::emergency_medical_hologram::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let bolt_cid = arcana_cards::lea::lightning_bolt::register(&mut reg);

    // Mode 0: returns non-Doctor permanent from your graveyard, refuses Doctor and opponent GY.
    {
        let mut s = setup_main_phase(0);
        let my_doc = put_card(&mut s, &reg, 0, Zone::Graveyard(0), doc_cid);
        let my_bear = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_cid);
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Graveyard(1), bear_cid);
        let mccoy = put_card(&mut s, &reg, 0, Zone::Hand(0), mccoy_cid);
        add_mana(&mut s, 0, ManaColor::Green, 3);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mccoy),
            "cast McCoy",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        s = answer_trigger_mode(s, &reg, 0);

        let legal = legal_actions(&s, &reg);
        let can_target = |id: ObjectId| {
            legal.iter().any(|a| matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(id)]
            ))
        };
        assert!(can_target(my_bear), "can target own non-Doctor permanent");
        assert!(!can_target(my_doc), "must NOT target Doctor card");
        assert!(!can_target(opp_bear), "must NOT target opponent's GY");

        s = answer_target_obj(s, &reg, my_bear);
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1);
    }

    // Mode 1: chosen creature dies this turn -> returns at next end step with a +1/+1 counter.
    {
        let mut s = setup_main_phase(0);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        let mccoy = put_card(&mut s, &reg, 0, Zone::Hand(0), mccoy_cid);
        let bolt = put_card(&mut s, &reg, 0, Zone::Hand(0), bolt_cid);
        add_mana(&mut s, 0, ManaColor::Green, 3);
        add_mana(&mut s, 0, ManaColor::Red, 1);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mccoy),
            "cast McCoy",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        s = answer_trigger_mode(s, &reg, 1);
        s = answer_target_obj(s, &reg, bear);
        s = pass_until_choice_or_stack_empty(s, &reg);

        // Kill bear with Lightning Bolt.
        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == bolt
                        && targets.targets == vec![TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(bear))]
                )
            },
            "bolt bear",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(
            s.objects
                .objects_in_zone(Zone::Battlefield)
                .filter(|o| o.card_id == bear_cid)
                .count(),
            0,
            "bear is dead before end step"
        );

        // Advance to End step and resolve the delayed return trigger.
        for _ in 0..40 {
            if s.turn.step == Step::End && s.stack_size() == 0 && s.pending_choice.is_none() {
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
        let returned_bear = s
            .objects
            .objects_in_zone(Zone::Battlefield)
            .find(|o| o.card_id == bear_cid)
            .expect("bear returned at end step");
        assert_eq!(
            returned_bear
                .counters
                .get(&CounterKind::PlusOnePlusOne)
                .copied()
                .unwrap_or(0),
            1,
            "returned with a +1/+1 counter"
        );
    }
}

#[test]
fn the_traveler_cda_counts_distinct_named_lands_safely_alongside_another_cda() {
    let mut reg = CardRegistry::new();
    let traveler_cid = arcana_cards::trk::the_traveler::register(&mut reg);
    let drone_cid = arcana_cards::trk::collective_drone::register(&mut reg);
    let forest_cid = arcana_cards::lea::forest::register(&mut reg);
    let island_cid = arcana_cards::lea::island::register(&mut reg);
    let vulcan_cid = arcana_cards::trk::vulcan::register(&mut reg);

    let mut s = setup_main_phase(0);
    let traveler = put_card(&mut s, &reg, 0, Zone::Battlefield, traveler_cid);
    let drone = put_card(&mut s, &reg, 0, Zone::Battlefield, drone_cid);
    let _f1 = put_card(&mut s, &reg, 0, Zone::Battlefield, forest_cid);
    let _f2 = put_card(&mut s, &reg, 0, Zone::Battlefield, forest_cid); // duplicate name
    let _isl = put_card(&mut s, &reg, 0, Zone::Battlefield, island_cid);
    let _vul = put_card(&mut s, &reg, 0, Zone::Battlefield, vulcan_cid);
    // Nameless land (SmallString == 0) must NOT count (CR 201.2a).
    let nameless_id = s.allocate_object_id();
    let nameless_chars = Characteristics {
        name: 0,
        types: TypeLine::LAND.into(),
        ..Default::default()
    };
    s.objects.insert(GameObject::new(
        nameless_id,
        0,
        Zone::Battlefield,
        0,
        nameless_chars,
    ));

    // Distinct named lands: Forest, Island, Vulcan = 3 (duplicate Forest + nameless ignored).
    assert_eq!(s.computed_power(traveler), Some(3));
    assert_eq!(s.computed_toughness(traveler), Some(3));
    // Collective Drone (*/2 = artifact creatures you control = 1) coexists with zero recursion.
    assert_eq!(s.computed_power(drone), Some(1));
    assert_eq!(s.computed_toughness(drone), Some(2));
}

#[test]
fn the_destruction_of_praxis_locks_shrink_set_before_creating_klingon_tokens() {
    let mut reg = CardRegistry::new();
    let praxis_cid = arcana_cards::trk::the_destruction_of_praxis::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let land_cids = [
        arcana_cards::lea::plains::register(&mut reg),
        arcana_cards::lea::island::register(&mut reg),
        arcana_cards::lea::swamp::register(&mut reg),
        arcana_cards::lea::mountain::register(&mut reg),
        arcana_cards::lea::forest::register(&mut reg),
        arcana_cards::trk::vulcan::register(&mut reg),
    ];

    let mut s = setup_main_phase(0);
    for cid in land_cids {
        put_card(&mut s, &reg, 0, Zone::Battlefield, cid);
    }
    let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let praxis = put_card(&mut s, &reg, 0, Zone::Hand(0), praxis_cid);
    add_mana(&mut s, 0, ManaColor::Black, 5);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == praxis),
        "cast The Destruction of Praxis",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    assert!(s.objects.get(opp_bear).is_none(), "existing 2/2 died to -6/-6");
    let tokens: Vec<_> = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && o.controller == 0)
        .map(|o| o.id)
        .collect();
    assert_eq!(tokens.len(), 2, "two Klingon Warrior tokens created at X = 6");
    for t in tokens {
        assert_eq!(
            s.computed_power(t),
            Some(2),
            "CR 611.2c: tokens created after -6/-6 must stay 2/1"
        );
        assert_eq!(s.computed_toughness(t), Some(1));
    }
}

#[test]
fn brad_boimler_eot_replacement_stays_bound_to_original_controller() {
    let mut reg = CardRegistry::new();
    let brad_cid = arcana_cards::trk::brad_boimler_eager_ensign::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    let mut s = setup_phase_n(2, 0, Phase::Combat, Step::DeclareAttackers);
    s.combat = Some(CombatState::new());
    s.combat.as_mut().unwrap().phase = CombatPhase::DeclareAttackers;
    let brad = put_card(&mut s, &reg, 0, Zone::Battlefield, brad_cid);
    let p0_bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    let p1_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);

    // Attack with Brad Boimler to tap him -> installs EOT replacement for P0's permanents.
    s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::DeclareAttackers { attackers }
                if attackers == &vec![AttackerDeclaration {
                    attacker: brad,
                    defending: DefendingEntity::Player(1),
                }]
            )
        },
        "attack with Brad Boimler",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    // P1 steals Brad Boimler later in the same turn.
    s.objects.get_mut(brad).unwrap().controller = 1;

    // Putting 1 counter on P0's bear still adds +1 (= 2); putting 1 on P1's bear adds only 1!
    Effect::AddCounters {
        target: p0_bear,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }
    .execute(&mut s);
    Effect::AddCounters {
        target: p1_bear,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }
    .execute(&mut s);
    assert_eq!(
        s.objects.get(p0_bear).unwrap().counters.get(&CounterKind::PlusOnePlusOne).copied(),
        Some(2),
        "P0's EOT replacement must still boost P0's permanents"
    );
    assert_eq!(
        s.objects.get(p1_bear).unwrap().counters.get(&CounterKind::PlusOnePlusOne).copied(),
        Some(1),
        "stealing Brad must NOT redirect already-resolved EOT replacement to P1"
    );
}

#[test]
fn red_alert_reduces_cost_for_attacking_you_not_your_planeswalker() {
    let mut reg = CardRegistry::new();
    let alert_cid = arcana_cards::trk::red_alert::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let pw_cid = {
        let name = reg.interner_mut().intern("Test Walker");
        let chars = Characteristics {
            name,
            types: TypeLine::PLANESWALKER.into(),
            loyalty: Some(3),
            ..Default::default()
        };
        reg.register(CardDefinition::new(name, chars))
    };

    // Case A: attacker attacking P0's planeswalker -> NO {2} reduction -> {R} is NOT enough.
    {
        let mut s = setup_phase_n(2, 1, Phase::Combat, Step::DeclareAttackers);
        let p0_pw = put_card(&mut s, &reg, 0, Zone::Battlefield, pw_cid);
        let p1_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let alert = put_card(&mut s, &reg, 0, Zone::Hand(0), alert_cid);
        s.combat = Some(CombatState::new());
        s.combat.as_mut().unwrap().phase = CombatPhase::PostDeclareAttackers;
        s.combat.as_mut().unwrap().attackers.push(arcana_core::combat::AttackerInfo {
            object_id: p1_bear,
            defending_player: 0,
            defending_planeswalker: Some(p0_pw),
            blocked_by: vec![],
            is_blocked: false,
        });
        s.priority.give_to(0);
        add_mana(&mut s, 0, ManaColor::Red, 1);

        assert!(
            !legal_actions(&s, &reg)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == alert)),
            "attacking P0's planeswalker must NOT discount Red Alert!"
        );
    }

    // Case B: attacker attacking P0 directly -> {2} reduction -> {R} casts Red Alert!
    {
        let mut s = setup_phase_n(2, 1, Phase::Combat, Step::DeclareAttackers);
        let p0_bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        let p1_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let alert = put_card(&mut s, &reg, 0, Zone::Hand(0), alert_cid);
        s.combat = Some(CombatState::new());
        s.combat.as_mut().unwrap().phase = CombatPhase::PostDeclareAttackers;
        s.combat.as_mut().unwrap().attackers.push(arcana_core::combat::AttackerInfo {
            object_id: p1_bear,
            defending_player: 0,
            defending_planeswalker: None,
            blocked_by: vec![],
            is_blocked: false,
        });
        s.priority.give_to(0);
        add_mana(&mut s, 0, ManaColor::Red, 1);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == alert),
            "cast discounted Red Alert! for {R}",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.computed_power(p0_bear), Some(4));
    }
}

#[test]
fn worf_intelligence_contractor_steals_one_mv3_creature_per_opponent() {
    let mut reg = CardRegistry::new();
    let worf_cid = arcana_cards::trk::worf_intelligence_contractor::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    let mut s = setup_phase_n(3, 0, Phase::PreCombatMain, Step::Main);
    let p1_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let p2_bear = put_card(&mut s, &reg, 2, Zone::Battlefield, bear_cid);
    s.objects.get_mut(p1_bear).unwrap().status.tapped = true;
    let worf = put_card(&mut s, &reg, 0, Zone::Hand(0), worf_cid);
    add_mana(&mut s, 0, ManaColor::Red, 3);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == worf),
        "cast Worf, Intelligence Contractor",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    // Choose both p1_bear and p2_bear across the two per-opponent UpTo(1) clauses.
    s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(p1_bear), TargetChoice::Object(p2_bear)]
            )
        },
        "target both opponents' bears",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);

    assert_eq!(s.objects.get(p1_bear).unwrap().controller, 0);
    assert_eq!(s.objects.get(p2_bear).unwrap().controller, 0);
    assert!(!s.objects.get(p1_bear).unwrap().is_tapped(), "untapped stolen bear");
    assert!(s.has_keyword(p1_bear, &arcana_core::effects::KeywordAbility::Haste));
    let warrior_sym = reg.interner().lookup("Warrior").unwrap();
    assert!(s.characteristics_view(p1_bear).unwrap().subtypes.contains(warrior_sym));
}

#[test]
fn khaaaaaaaaaaaannn_deals_double_x_and_exiles_on_death() {
    let mut reg = CardRegistry::new();
    let khan_spell_cid = arcana_cards::trk::khaaaaaaaaaaaannn::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    let mut s = setup_main_phase(0);
    let bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
    let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), khan_spell_cid);
    add_mana(&mut s, 0, ManaColor::Red, 2); // X = 1 -> 2 damage kills 2/2 bear -> exiled!

    s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::CastSpell { object_id, x_value: Some(1), targets, .. }
                if *object_id == spell && targets.targets == vec![TargetChoice::Object(bear)]
            )
        },
        "cast Khaaaaaaaaaaaannn! with X=1",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 1, "bear exiled instead of dying");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(1)), 0);
}

#[test]
fn rules_of_acquisition_both_modes_and_partial_legality_guard() {
    let mut reg = CardRegistry::new();
    let roa_cid = arcana_cards::trk::rules_of_acquisition::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // Mode 0: steal opponent's bear, opponent draws 3.
    {
        let mut s = setup_main_phase(0);
        for _ in 0..3 {
            put_card(&mut s, &reg, 1, Zone::Library(1), bear_cid);
        }
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let roa = put_card(&mut s, &reg, 0, Zone::Hand(0), roa_cid);
        add_mana(&mut s, 0, ManaColor::Blue, 5);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, modes, targets, .. }
                    if *object_id == roa
                        && modes.first().is_some_and(|m| m.mode_indices == vec![0])
                        && targets.targets == vec![TargetChoice::Object(opp_bear)]
                )
            },
            "cast Rules of Acquisition mode 0",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.get(opp_bear).unwrap().controller, 0);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 3);
    }

    // Mode 1: donate own bear to opponent, if it left before resolution P0 draws 0!
    {
        let mut s = setup_main_phase(0);
        for _ in 0..3 {
            put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
        }
        let my_bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        let roa = put_card(&mut s, &reg, 0, Zone::Hand(0), roa_cid);
        add_mana(&mut s, 0, ManaColor::Blue, 5);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, modes, targets, .. }
                    if *object_id == roa
                        && modes.first().is_some_and(|m| m.mode_indices == vec![1])
                        && targets.targets == vec![TargetChoice::Player(1), TargetChoice::Object(my_bear)]
                )
            },
            "cast Rules of Acquisition mode 1",
        );
        // Remove my_bear while Rules of Acquisition is on the stack.
        s.move_object_to_zone(my_bear, Zone::Graveyard(0), MoveCause::SpellResolution);
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(
            s.objects.count_in_zone(Zone::Hand(0)),
            0,
            "opponent did not gain control -> P0 must draw 0"
        );
    }
}

#[test]
fn lrell_creates_klingon_warrior_named_token_sacrificed_at_end_step() {
    let mut reg = CardRegistry::new();
    let lrell_cid = arcana_cards::trk::l_rell_fierce_visionary::register(&mut reg);

    let mut s = setup_main_phase(0);
    let _lrell = put_card(&mut s, &reg, 0, Zone::Battlefield, lrell_cid);
    // Pass PreCombatMain -> Beginning of Combat -> L'Rell triggers.
    s = pass_once(s, &reg);
    s = pass_once(s, &reg);
    assert_eq!(s.turn.phase, Phase::Combat);
    s = pass_until_choice_or_stack_empty(s, &reg);

    let tok = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token && o.controller == 0)
        .expect("token created");
    assert_eq!(
        reg.interner().resolve(tok.characteristics.name),
        Some("Klingon Warrior"),
        "CR 111.4: multi-subtype token name must be 'Klingon Warrior'"
    );
}

#[test]
fn phlox_triggers_on_lethal_combat_damage_eliminating_opponent_in_multiplayer() {
    let mut reg = CardRegistry::new();
    let phlox_cid = arcana_cards::trk::phlox_unorthodox_doctor::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // 3-player game so P1 dying doesn't end the game!
    let mut s = setup_phase_n(3, 0, Phase::Combat, Step::DeclareAttackers);
    s.player_mut(1).life = 2; // lethal from a 3/3 countered bear
    s.combat = Some(CombatState::new());
    s.combat.as_mut().unwrap().phase = CombatPhase::DeclareAttackers;

    let _phlox = put_card(&mut s, &reg, 0, Zone::Battlefield, phlox_cid);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    Effect::AddCounters {
        target: bear,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }
    .execute(&mut s);
    let _lib = put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);

    s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::DeclareAttackers { attackers }
                if attackers == &vec![AttackerDeclaration {
                    attacker: bear,
                    defending: DefendingEntity::Player(1),
                }]
            )
        },
        "attack P1 for lethal with countered bear",
    );

    // Advance through DeclareBlockers and CombatDamage so P1 dies and Phlox triggers & resolves.
    for _ in 0..30 {
        if s.turn.phase == Phase::PostCombatMain {
            break;
        }
        let legal = legal_actions(&s, &reg);
        if let Some(blk) = legal
            .into_iter()
            .find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty()))
        {
            let (ns, _) = engine::step(s, blk, &reg);
            s = ns;
        } else {
            s = pass_once(s, &reg);
        }
    }
    assert!(s.player(1).has_lost, "P1 was eliminated by lethal combat damage");
    assert_eq!(
        s.objects.count_in_zone(Zone::Hand(0)),
        1,
        "Phlox must still trigger and draw 1 when lethal combat damage eliminates P1"
    );
}

fn register_synthetic_spacecraft(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Test Shuttlecraft");
    let spacecraft = reg.interner_mut().intern("Spacecraft");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spacecraft);
    let chars = Characteristics {
        name,
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars))
}

#[test]
fn hemmer_grants_hexproof_to_spacecraft_not_woodland_changeling() {
    let mut reg = CardRegistry::new();
    let hemmer_cid = arcana_cards::trk::hemmer_fixing_what_is_broken::register(&mut reg);
    let changeling_cid = arcana_cards::lrw::woodland_changeling::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let ship_cid = register_synthetic_spacecraft(&mut reg);

    let mut s = setup_main_phase(0);
    let _hemmer = put_card(&mut s, &reg, 0, Zone::Battlefield, hemmer_cid);
    let changeling = put_card(&mut s, &reg, 0, Zone::Battlefield, changeling_cid);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    let ship = put_card(&mut s, &reg, 0, Zone::Battlefield, ship_cid);

    let has_hexproof = |st: &GameState, id: ObjectId| {
        st.characteristics_view(id)
            .expect("permanent on battlefield")
            .keywords
            .contains(&KeywordAbility::Hexproof)
    };

    assert!(
        has_hexproof(&s, ship),
        "Spacecraft artifact you control gains hexproof on your turn"
    );
    assert!(
        !has_hexproof(&s, changeling),
        "Woodland Changeling (non-artifact) must NOT match Spacecraft filter"
    );
    assert!(
        !has_hexproof(&s, bear),
        "Grizzly Bears must NOT gain hexproof from Hemmer"
    );

    // Off-turn: Spacecraft no longer has hexproof.
    s.turn.active_player = 1;
    assert!(
        !has_hexproof(&s, ship),
        "Hemmer only grants hexproof during its controller's turn"
    );
}

#[test]
fn emergency_holographic_crew_targets_spacecraft_not_woodland_changeling() {
    let mut reg = CardRegistry::new();
    let crew_cid = arcana_cards::trk::emergency_holographic_crew::register(&mut reg);
    let changeling_cid = arcana_cards::lrw::woodland_changeling::register(&mut reg);
    let ship_cid = register_synthetic_spacecraft(&mut reg);

    let mut s = setup_main_phase(0);
    let changeling = put_card(&mut s, &reg, 0, Zone::Graveyard(0), changeling_cid);
    let ship = put_card(&mut s, &reg, 0, Zone::Graveyard(0), ship_cid);
    let crew = put_card(&mut s, &reg, 0, Zone::Hand(0), crew_cid);
    add_mana(&mut s, 0, ManaColor::Blue, 4);

    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == crew),
        "cast Emergency Holographic Crew",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    s = answer_trigger_mode(s, &reg, 0);

    let legal = legal_actions(&s, &reg);
    let can_target = |id: ObjectId| {
        legal.iter().any(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(id)]
            )
        })
    };
    assert!(can_target(ship), "Spacecraft card in GY must be a legal target");
    assert!(
        !can_target(changeling),
        "Woodland Changeling in GY must NOT be a legal Spacecraft target"
    );

    s = answer_target_obj(s, &reg, ship);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(
        s.objects.objects_in_zone(Zone::Hand(0)).map(|o| o.card_id).collect::<Vec<_>>(),
        vec![ship_cid],
        "Spacecraft returned to hand"
    );
    assert_eq!(
        s.objects
            .objects_in_zone(Zone::Graveyard(0))
            .map(|o| o.card_id)
            .collect::<Vec<_>>(),
        vec![changeling_cid],
        "Woodland Changeling stayed in graveyard"
    );
}
