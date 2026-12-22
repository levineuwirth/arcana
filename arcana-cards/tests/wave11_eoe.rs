// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 11 (`eoe` — Edge of Eternities):
//! - The Endstone (PlayLand & SpellCast draw triggers, non-PlayLand land entry ignored,
//!   CR 119.5 end-step life set via GainLife/LoseLife firing triggers, odd starting life div_ceil)
//! - Systems Override (Spacecraft gets 10 charge counters removed at end step; Universal Automaton
//!   Artifact Creature Changeling gets 0 charge counters)
//! - Lost in Space (owner chooses top vs bottom via Effect::May, then caster surveils 1)
//! - Comet Crawler (optional sacrifice of another creature/artifact on attack -> +2/+0, never self)
//! - Cosmogoyf (Layer-7a */1+* CDA counts cards you own in exile, ignores opponent-owned cards)
//! - Fungal Colossus (differently named lands cost reduction excluding nameless lands, CR 201.2a)
//! - Lashwhip Predator (3p: ignores creatures controlled by an eliminated opponent)
//! - Nutrient Block (Indestructible survives Destroy; sacrificing from battlefield gains 3 and draws;
//!   discarding from hand does not draw)
//! - Scour for Scrap (choose-both modes tutors artifact + returns own GY artifact, refuses opp GY)
//! - Consult the Star Charts (unkicked picks 1 of X lands; kicked picks 2 of X lands)
//! - Thrumming Hivepool (Affinity for Slivers incl. Changeling, Double Strike + Haste static,
//!   upkeep two 1/1 Sliver tokens)
//! - Zealous Display (+2/+0 snapshot on your turn without untap; +2/+0 + untap on opponent's turn)

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, CombatPhase, CombatState, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::stack::ModeChoice;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine};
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
    for _ in 0..32 {
        if s.pending_choice.is_some() || s.stack_size() == 0 {
            break;
        }
        s = pass_once(s, reg);
    }
    s
}

fn answer_yes_no(s: GameState, reg: &CardRegistry, answer: bool) -> GameState {
    step_matching(
        s,
        reg,
        |a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::YesNo { answer: ans },
                    ..
                } if *ans == answer
            )
        },
        if answer { "answer Yes" } else { "answer No" },
    )
}

fn register_synthetic_spacecraft(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Test Starship");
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
fn the_endstone_draws_on_play_land_and_cast_and_sets_life_via_cr_119_5() {
    let mut reg = CardRegistry::new();
    let endstone_cid = arcana_cards::eoe::the_endstone::register(&mut reg);
    let plains_cid = arcana_cards::lea::plains::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let bolt_cid = arcana_cards::lea::lightning_bolt::register(&mut reg);

    // 1. PlayLand draws 1; SpellCast draws 1; non-PlayLand entry does NOT draw;
    //    end step at 20 life -> loses 10 life (emits LifeLost).
    {
        let mut s = setup_main_phase(0);
        let _endstone = put_card(&mut s, &reg, 0, Zone::Battlefield, endstone_cid);
        let hand_plains = put_card(&mut s, &reg, 0, Zone::Hand(0), plains_cid);
        let hand_bolt = put_card(&mut s, &reg, 0, Zone::Hand(0), bolt_cid);
        let gy_plains = put_card(&mut s, &reg, 0, Zone::Graveyard(0), plains_cid);
        for _ in 0..5 {
            put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
        }

        // Play land -> draws 1 card.
        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == hand_plains),
            "play Plains",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 2, "drew 1 from PlayLand");

        // Cast a spell targeting P1 -> draws 1 card (P0 stays at 20 life).
        add_mana(&mut s, 0, ManaColor::Red, 1);
        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == hand_bolt
                        && targets.targets == vec![TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))]
                )
            },
            "cast Lightning Bolt at P1",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 2, "cast bolt (-1) and drew (+1)");

        // Returning a land from GY (not PlayLand) must NOT trigger The Endstone.
        Effect::ReturnFromGraveyardToBattlefield { target: gy_plains }.execute(&mut s);
        s = pass_once(s, &reg);
        assert_eq!(s.stack_size(), 0, "non-PlayLand entry does not trigger The Endstone");
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 2, "non-PlayLand entry does not draw");

        // Advance to P0's End step -> 20 -> 10 via LifeLost event.
        for _ in 0..30 {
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
        assert_eq!(s.player(0).life, 10, "end step set 20 -> 10");
        assert!(
            s.event_log.iter().any(|e| matches!(
                e,
                GameEvent::LifeLost { player: 0, amount: 10 }
            )),
            "CR 119.5: lowering life total emits LifeLost"
        );
    }

    // 2. Odd starting life (21 -> 11) from 4 life -> gains 7 life (emits LifeGained).
    {
        let mut s = setup_phase_n(2, 0, Phase::PostCombatMain, Step::Main);
        s.format.starting_life = 21;
        s.player_mut(0).life = 4;
        let _endstone = put_card(&mut s, &reg, 0, Zone::Battlefield, endstone_cid);

        for _ in 0..10 {
            if s.turn.step == Step::End && s.stack_size() == 0 {
                break;
            }
            s = pass_once(s, &reg);
        }
        assert_eq!(s.player(0).life, 11, "21.div_ceil(2) == 11");
        assert!(
            s.event_log.iter().any(|e| matches!(
                e,
                GameEvent::LifeGained { player: 0, amount: 7 }
            )),
            "CR 119.5: raising life total emits LifeGained"
        );
    }
}

#[test]
fn systems_override_charges_spacecraft_but_not_artifact_changeling() {
    let mut reg = CardRegistry::new();
    let override_cid = arcana_cards::eoe::systems_override::register(&mut reg);
    let ship_cid = register_synthetic_spacecraft(&mut reg);
    let automaton_cid = arcana_cards::mh1::universal_automaton::register(&mut reg);

    // 1. Stealing a real Spacecraft adds 10 charge counters, then removes 10 at end step.
    {
        let mut s = setup_main_phase(0);
        let ship = put_card(&mut s, &reg, 1, Zone::Battlefield, ship_cid);
        s.objects.get_mut(ship).unwrap().status.tapped = true;
        let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), override_cid);
        add_mana(&mut s, 0, ManaColor::Red, 3);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == spell && targets.targets == vec![TargetChoice::Object(ship)]
                )
            },
            "cast Systems Override on Spacecraft",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        let obj = s.objects.get(ship).unwrap();
        assert_eq!(obj.controller, 0);
        assert!(!obj.is_tapped());
        assert_eq!(obj.counters.get(&CounterKind::Charge).copied().unwrap_or(0), 10);

        // Advance to End step -> delayed trigger removes 10 charge counters.
        for _ in 0..30 {
            if s.turn.step == Step::End && s.stack_size() == 0 {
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
        assert_eq!(
            s.objects
                .get(ship)
                .unwrap()
                .counters
                .get(&CounterKind::Charge)
                .copied()
                .unwrap_or(0),
            0,
            "10 charge counters removed at next end step"
        );
    }

    // 2. Stealing Universal Automaton (Artifact Creature — Shapeshifter with Changeling)
    //    must NOT add charge counters!
    {
        let mut s = setup_main_phase(0);
        let auto = put_card(&mut s, &reg, 1, Zone::Battlefield, automaton_cid);
        let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), override_cid);
        add_mana(&mut s, 0, ManaColor::Red, 3);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == spell && targets.targets == vec![TargetChoice::Object(auto)]
                )
            },
            "cast Systems Override on Universal Automaton",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.get(auto).unwrap().controller, 0);
        assert_eq!(
            s.objects
                .get(auto)
                .unwrap()
                .counters
                .get(&CounterKind::Charge)
                .copied()
                .unwrap_or(0),
            0,
            "Artifact Changeling must NOT be treated as a Spacecraft"
        );
    }
}

#[test]
fn lost_in_space_owner_chooses_top_or_bottom_then_caster_surveils() {
    let mut reg = CardRegistry::new();
    let lost_cid = arcana_cards::eoe::lost_in_space::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let plains_cid = arcana_cards::lea::plains::register(&mut reg);

    for choose_top in [true, false] {
        let mut s = setup_main_phase(0);
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        let _opp_lib = put_card(&mut s, &reg, 1, Zone::Library(1), plains_cid);
        let _my_lib = put_card(&mut s, &reg, 0, Zone::Library(0), plains_cid);
        let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), lost_cid);
        add_mana(&mut s, 0, ManaColor::Blue, 4);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == spell && targets.targets == vec![TargetChoice::Object(opp_bear)]
                )
            },
            "cast Lost in Space",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(
            s.pending_choice.as_ref().map(|c| c.choosing_player),
            Some(1),
            "target's owner (P1) chooses top or bottom"
        );
        s = answer_yes_no(s, &reg, choose_top);

        // Next pending choice must be P0's Surveil 1 (OrderCards).
        assert_eq!(
            s.pending_choice.as_ref().map(|c| c.choosing_player),
            Some(0),
            "caster (P0) gets Surveil 1 choice after owner's choice"
        );
        let surveil_act = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::SubmitResolutionChoice { .. }))
            .expect("surveil choice");
        let (ns, _) = engine::step(s, surveil_act, &reg);
        s = ns;

        let p1_lib: Vec<CardId> = s
            .objects
            .objects_in_zone(Zone::Library(1))
            .map(|o| o.card_id)
            .collect();
        // Library order: top is last element (or checked via top_of_library).
        let top_cid = s
            .top_of_library(1)
            .and_then(|id| s.objects.get(id))
            .map(|o| o.card_id);
        assert_eq!(p1_lib.len(), 2);
        if choose_top {
            assert_eq!(top_cid, Some(bear_cid), "owner put Bear on top");
        } else {
            assert_eq!(top_cid, Some(plains_cid), "owner put Bear on bottom");
        }
    }
}

#[test]
fn comet_crawler_optional_sacrifice_excludes_self_and_pumps() {
    let mut reg = CardRegistry::new();
    let crawler_cid = arcana_cards::eoe::comet_crawler::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // 1. Alone on battlefield -> no other creature/artifact, so no May prompt and stays 2/3.
    {
        let mut s = setup_phase_n(2, 0, Phase::Combat, Step::DeclareAttackers);
        s.combat = Some(CombatState::new());
        s.combat.as_mut().unwrap().phase = CombatPhase::DeclareAttackers;
        let crawler = put_card(&mut s, &reg, 0, Zone::Battlefield, crawler_cid);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::DeclareAttackers { attackers }
                    if attackers == &vec![AttackerDeclaration {
                        attacker: crawler,
                        defending: DefendingEntity::Player(1),
                    }]
                )
            },
            "attack alone with Comet Crawler",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert!(s.pending_choice.is_none(), "no prompt when no other sacrifice exists");
        assert_eq!(s.characteristics_view(crawler).unwrap().power, Some(PtValue::Fixed(2)));
    }

    // 2. With a Bear -> accepting May sacrifices Bear (cannot pick self) and pumps +2/+0 to 4/3.
    {
        let mut s = setup_phase_n(2, 0, Phase::Combat, Step::DeclareAttackers);
        s.combat = Some(CombatState::new());
        s.combat.as_mut().unwrap().phase = CombatPhase::DeclareAttackers;
        let crawler = put_card(&mut s, &reg, 0, Zone::Battlefield, crawler_cid);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::DeclareAttackers { attackers }
                    if attackers == &vec![AttackerDeclaration {
                        attacker: crawler,
                        defending: DefendingEntity::Player(1),
                    }]
                )
            },
            "attack with Comet Crawler alongside Bear",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        s = answer_yes_no(s, &reg, true);
        if s.pending_choice.is_some() {
            s = step_matching(
                s,
                &reg,
                |a| {
                    matches!(
                        a,
                        Action::SubmitResolutionChoice {
                            response: ChoiceResponse::PickCards { picked },
                            ..
                        } if picked == &vec![bear]
                    )
                },
                "sacrifice Bear",
            );
        }
        assert!(s.objects.get(bear).is_none(), "Bear was sacrificed");
        assert_eq!(s.characteristics_view(crawler).unwrap().power, Some(PtValue::Fixed(4)));
        assert_eq!(s.characteristics_view(crawler).unwrap().toughness, Some(PtValue::Fixed(3)));
    }
}

#[test]
fn cosmogoyf_counts_only_cards_you_own_in_exile() {
    let mut reg = CardRegistry::new();
    let goyf_cid = arcana_cards::eoe::cosmogoyf::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    let mut s = setup_main_phase(0);
    let goyf = put_card(&mut s, &reg, 0, Zone::Battlefield, goyf_cid);
    assert_eq!(s.characteristics_view(goyf).unwrap().power, Some(PtValue::Fixed(0)));
    assert_eq!(s.characteristics_view(goyf).unwrap().toughness, Some(PtValue::Fixed(1)));

    // Opponent-owned exiled card does not count; 2 of your exiled cards make it 2/3.
    put_card(&mut s, &reg, 1, Zone::Exile, bear_cid);
    assert_eq!(s.characteristics_view(goyf).unwrap().power, Some(PtValue::Fixed(0)));
    put_card(&mut s, &reg, 0, Zone::Exile, bear_cid);
    put_card(&mut s, &reg, 0, Zone::Exile, bear_cid);
    assert_eq!(s.characteristics_view(goyf).unwrap().power, Some(PtValue::Fixed(2)));
    assert_eq!(s.characteristics_view(goyf).unwrap().toughness, Some(PtValue::Fixed(3)));
}

#[test]
fn fungal_colossus_and_lashwhip_predator_cost_reductions() {
    let mut reg = CardRegistry::new();
    let colossus_cid = arcana_cards::eoe::fungal_colossus::register(&mut reg);
    let lashwhip_cid = arcana_cards::eoe::lashwhip_predator::register(&mut reg);
    let plains_cid = arcana_cards::lea::plains::register(&mut reg);
    let forest_cid = arcana_cards::lea::forest::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // Fungal Colossus: 2 differently named lands + 1 duplicate + 1 nameless land -> discount 2 ({4}{G}).
    {
        let mut s = setup_main_phase(0);
        put_card(&mut s, &reg, 0, Zone::Battlefield, plains_cid);
        put_card(&mut s, &reg, 0, Zone::Battlefield, plains_cid);
        put_card(&mut s, &reg, 0, Zone::Battlefield, forest_cid);
        let nameless = put_card(&mut s, &reg, 0, Zone::Battlefield, forest_cid);
        s.objects.get_mut(nameless).unwrap().characteristics.name = 0;

        let colossus = put_card(&mut s, &reg, 0, Zone::Hand(0), colossus_cid);
        add_mana(&mut s, 0, ManaColor::Green, 4);
        assert!(
            !legal_actions(&s, &reg)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == colossus)),
            "4 mana is not enough (discount is 2, needs 5)"
        );
        add_mana(&mut s, 0, ManaColor::Green, 1);
        assert!(
            legal_actions(&s, &reg)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == colossus)),
            "5 mana casts Fungal Colossus with 2 differently named lands"
        );
    }

    // Lashwhip Predator in 3p: 2 creatures on living P1 + 2 on eliminated P2 -> NO discount (needs 6).
    {
        let mut s = setup_phase_n(3, 0, Phase::PreCombatMain, Step::Main);
        s.player_mut(2).has_lost = true;
        put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        put_card(&mut s, &reg, 2, Zone::Battlefield, bear_cid);
        put_card(&mut s, &reg, 2, Zone::Battlefield, bear_cid);

        let pred = put_card(&mut s, &reg, 0, Zone::Hand(0), lashwhip_cid);
        add_mana(&mut s, 0, ManaColor::Green, 4);
        assert!(
            !legal_actions(&s, &reg)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == pred)),
            "eliminated P2's creatures must NOT discount Lashwhip Predator"
        );
        // Adding a 3rd creature for living P1 enables the {2} discount ({2}{G}{G} = 4 mana).
        put_card(&mut s, &reg, 1, Zone::Battlefield, bear_cid);
        assert!(
            legal_actions(&s, &reg)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == pred)),
            "3 creatures controlled by living opponents discounts Lashwhip Predator to 4 mana"
        );
    }
}

#[test]
fn nutrient_block_indestructible_and_battlefield_to_graveyard_draw() {
    let mut reg = CardRegistry::new();
    let block_cid = arcana_cards::eoe::nutrient_block::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    let mut s = setup_main_phase(0);
    let block = put_card(&mut s, &reg, 0, Zone::Battlefield, block_cid);
    let hand_block = put_card(&mut s, &reg, 0, Zone::Hand(0), block_cid);
    put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
    put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);

    // Destroy fails because Nutrient Block is Indestructible.
    Effect::DestroyPermanent { target: block }.execute(&mut s);
    assert!(s.objects.get(block).is_some_and(|o| o.zone == Zone::Battlefield));

    // Activating {2}, {T}, Sacrifice gains 3 life AND triggers draw 1.
    add_mana(&mut s, 0, ManaColor::Colorless, 2);
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::ActivateAbility { source, ability_index: 0, .. } if *source == block),
        "activate Nutrient Block",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.player(0).life, 23, "gained 3 life");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 2, "kept hand_block + drew 1 from LTB trigger");

    // Discarding another Nutrient Block from hand does NOT trigger draw.
    s.move_object_to_zone(hand_block, Zone::Graveyard(0), MoveCause::Cost);
    s = pass_once(s, &reg);
    assert_eq!(s.stack_size(), 0, "discarding from hand does not trigger Nutrient Block");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "discarding from hand does not draw");
}

#[test]
fn scour_for_scrap_choose_both_tutors_and_returns_own_graveyard_artifact() {
    let mut reg = CardRegistry::new();
    let scour_cid = arcana_cards::eoe::scour_for_scrap::register(&mut reg);
    let block_cid = arcana_cards::eoe::nutrient_block::register(&mut reg);
    let scroll_cid = arcana_cards::eoe::all_fates_scroll::register(&mut reg);

    let mut s = setup_main_phase(0);
    let lib_art = put_card(&mut s, &reg, 0, Zone::Library(0), scroll_cid);
    let my_gy_art = put_card(&mut s, &reg, 0, Zone::Graveyard(0), block_cid);
    let opp_gy_art = put_card(&mut s, &reg, 1, Zone::Graveyard(1), block_cid);
    let scour = put_card(&mut s, &reg, 0, Zone::Hand(0), scour_cid);
    add_mana(&mut s, 0, ManaColor::Blue, 4);

    // Must NOT allow targeting opponent's graveyard artifact.
    let legal = legal_actions(&s, &reg);
    assert!(
        !legal.iter().any(|a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
            if *object_id == scour && targets.targets.contains(&TargetChoice::Object(opp_gy_art))
        )),
        "Mode 2 must not target opponent's graveyard"
    );

    // Cast choosing both modes [0, 1] targeting my_gy_art.
    s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == scour
                    && modes == &vec![ModeChoice::new(vec![0, 1])]
                    && targets.targets == vec![TargetChoice::Object(my_gy_art)]
            )
        },
        "cast Scour for Scrap choosing both modes",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    // Mode 0 tutor picks lib_art, then Mode 1 resumes and returns my_gy_art.
    s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked },
                    ..
                } if picked == &vec![lib_art]
            )
        },
        "tutor All-Fates Scroll",
    );
    let hand_cids: Vec<CardId> = s
        .objects
        .objects_in_zone(Zone::Hand(0))
        .map(|o| o.card_id)
        .collect();
    assert!(hand_cids.contains(&scroll_cid), "tutored artifact into hand");
    assert!(hand_cids.contains(&block_cid), "returned own GY artifact into hand");
}

#[test]
fn consult_the_star_charts_unkicked_and_kicked() {
    let mut reg = CardRegistry::new();
    let consult_cid = arcana_cards::eoe::consult_the_star_charts::register(&mut reg);
    let plains_cid = arcana_cards::lea::plains::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    for kicked in [false, true] {
        let mut s = setup_main_phase(0);
        for _ in 0..3 {
            put_card(&mut s, &reg, 0, Zone::Battlefield, plains_cid);
        }
        let mut lib_ids = Vec::new();
        for _ in 0..4 {
            lib_ids.push(put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid));
        }
        let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), consult_cid);
        add_mana(&mut s, 0, ManaColor::Blue, if kicked { 4 } else { 2 });

        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, additional_costs, .. }
                    if *object_id == spell && !additional_costs.is_empty() == kicked
                )
            },
            if kicked { "cast Consult kicked" } else { "cast Consult unkicked" },
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        let want_picks = if kicked { 2 } else { 1 };
        s = step_matching(
            s,
            &reg,
            |a| {
                matches!(
                    a,
                    Action::SubmitResolutionChoice {
                        response: ChoiceResponse::PickCards { picked },
                        ..
                    } if picked.len() == want_picks
                )
            },
            "pick cards from Consult",
        );
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), want_picks);
        assert_eq!(s.objects.count_in_zone(Zone::Library(0)), 4 - want_picks);
    }
}

#[test]
fn thrumming_hivepool_and_zealous_display() {
    let mut reg = CardRegistry::new();
    let hivepool_cid = arcana_cards::eoe::thrumming_hivepool::register(&mut reg);
    let changeling_cid = arcana_cards::lrw::woodland_changeling::register(&mut reg);
    let display_cid = arcana_cards::eoe::zealous_display::register(&mut reg);
    let bear_cid = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // Thrumming Hivepool: Affinity counts Changelings (Sliver is a creature subtype),
    // grants Double Strike + Haste to Slivers you control, and creates two 1/1 colorless
    // Sliver creature tokens at the beginning of your upkeep.
    {
        let mut s = setup_main_phase(0);
        let ch1 = put_card(&mut s, &reg, 0, Zone::Battlefield, changeling_cid);
        let _ch2 = put_card(&mut s, &reg, 0, Zone::Battlefield, changeling_cid);
        let hive = put_card(&mut s, &reg, 0, Zone::Hand(0), hivepool_cid);
        add_mana(&mut s, 0, ManaColor::Colorless, 4); // 6 - 2 = 4

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == hive),
            "cast Thrumming Hivepool for {4} via Affinity for Slivers",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        let view = s.characteristics_view(ch1).unwrap();
        assert!(view.keywords.contains(&KeywordAbility::DoubleStrike));
        assert!(view.keywords.contains(&KeywordAbility::Haste));

        // Trigger upkeep on a fresh state at P0's Untap -> Upkeep.
        let mut s_up = setup_phase_n(2, 0, Phase::Beginning, Step::Untap);
        let _hive_bf = put_card(&mut s_up, &reg, 0, Zone::Battlefield, hivepool_cid);
        for _ in 0..10 {
            if s_up.turn.step == Step::Upkeep && s_up.stack_size() == 0 {
                break;
            }
            s_up = pass_once(s_up, &reg);
        }
        let sliver_tokens: Vec<_> = s_up
            .objects
            .objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token && o.controller == 0)
            .map(|o| o.id)
            .collect();
        assert_eq!(sliver_tokens.len(), 2, "upkeep trigger must create two Sliver tokens");
        for tok in sliver_tokens {
            let tv = s_up.characteristics_view(tok).unwrap();
            assert_eq!(tv.power, Some(PtValue::Fixed(1)));
            assert_eq!(tv.toughness, Some(PtValue::Fixed(1)));
            assert!(tv.keywords.contains(&KeywordAbility::DoubleStrike));
            assert!(tv.keywords.contains(&KeywordAbility::Haste));
        }
    }

    // Zealous Display: on your own turn pumps +2/+0 and does NOT untap; on opponent's
    // turn pumps +2/+0 AND untaps.
    {
        let mut s = setup_main_phase(0); // P0's own turn
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        s.objects.get_mut(bear).unwrap().status.tapped = true;
        let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), display_cid);
        add_mana(&mut s, 0, ManaColor::White, 3);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell),
            "cast Zealous Display on own turn",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.characteristics_view(bear).unwrap().power, Some(PtValue::Fixed(4)));
        assert!(
            s.objects.get(bear).unwrap().is_tapped(),
            "Zealous Display must NOT untap creatures on your own turn"
        );
    }
    {
        let mut s = setup_main_phase(1); // P1's turn, P0 casts Zealous Display
        s.priority.give_to(0);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
        s.objects.get_mut(bear).unwrap().status.tapped = true;
        let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), display_cid);
        add_mana(&mut s, 0, ManaColor::White, 3);

        s = step_matching(
            s,
            &reg,
            |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell),
            "cast Zealous Display on opponent's turn",
        );
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.characteristics_view(bear).unwrap().power, Some(PtValue::Fixed(4)));
        assert!(!s.objects.get(bear).unwrap().is_tapped(), "untapped on opponent's turn");
    }
}
