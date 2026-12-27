// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 8 (`Effect::May` harvest):
//! - Merrow Reejerey (`.with_static` lord pump + Merfolk cast `May` tap/untap)
//! - Emeria, the Sky Ruin (Changeling exclusion on Plains count + upkeep `May` reanimate)
//! - Aegis Sculptor (sequential `ChooseNFromZone(1, 1)` preserving full player choice at >= 9 graveyard cards + +1/+1 counter)
//! - Quest for the Gemblades (lethal combat damage to a creature still triggers via LKI + activation puts four +1/+1 counters)
//! - Grazilaxx, Illithid Scholar (multi-attacker combat damage batches to a single draw)
//! - Jeskai Ascendancy (noncreature spell pumps +1/+1, untaps creatures, and offers `May` loot)
//! - Retreat to Coralhelm (modal Landfall trigger: Mode 0 `May` tap/untap)
//! - Creepy Puppeteer (CR 603.4 intervening-if holds even if the other attacker changes control before resolution)
//! - Cartouche of Strength (CR 608.2d + CR 701.14b: non-creature host still offers `May` and deals 0 damage on Yes)
//! - Quest for Ancient Secrets (another card put into your graveyard offers the counter; its own sacrifice does not)

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::combat::DefendingEntity;
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine,
};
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

fn cast_card(s: GameState, reg: &CardRegistry, card: ObjectId) -> GameState {
    step_matching(
        s,
        reg,
        |a| matches!(a, Action::CastSpell { object_id: c, .. } if *c == card),
        "CastSpell",
    )
}

fn cast_card_with_target(
    s: GameState,
    reg: &CardRegistry,
    card: ObjectId,
    target: ObjectId,
) -> GameState {
    step_matching(
        s,
        reg,
        |a| {
            matches!(
                a,
                Action::CastSpell { object_id: c, targets, .. }
                if *c == card && targets.targets == vec![TargetChoice::Object(target)]
            )
        },
        "CastSpell(target)",
    )
}

fn pt(s: &GameState, id: ObjectId) -> Option<(i32, i32)> {
    Some((s.computed_power(id)?, s.computed_toughness(id)?))
}

fn counter_count(s: &GameState, id: ObjectId, kind: CounterKind) -> u32 {
    s.objects
        .get(id)
        .and_then(|o| o.counters.get(&kind).copied())
        .unwrap_or(0)
}

fn play_land(s: GameState, reg: &CardRegistry, land: ObjectId) -> GameState {
    step_matching(
        s,
        reg,
        |a| matches!(a, Action::PlayLand { object_id: c, .. } if *c == land),
        "PlayLand",
    )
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
        "YesNo",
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

fn pass_until_choice_or_stack_empty(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..32 {
        if s.pending_choice.is_some() || s.stack.is_empty() {
            break;
        }
        let (ns, _) = engine::step(s, Action::PassPriority, reg);
        s = ns;
    }
    s
}

fn pass_until_step(mut s: GameState, reg: &CardRegistry, target_step: Step) -> GameState {
    for _ in 0..40 {
        if s.turn.step == target_step || s.pending_choice.is_some() {
            break;
        }
        let (ns, _) = engine::step(s, Action::PassPriority, reg);
        s = ns;
    }
    s
}

fn register_vanilla_creature(
    reg: &mut CardRegistry,
    name_str: &str,
    cost: &str,
    color: ColorSet,
    subtypes: &[&str],
    power: i32,
    toughness: i32,
    changeling: bool,
) -> CardId {
    let name = reg.interner_mut().intern(name_str);
    let mut st = SubtypeSet::default();
    for s in subtypes {
        let sym = reg.interner_mut().intern(s);
        st.0.insert(sym);
    }
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse(cost).expect("valid cost")),
        colors: color,
        types: TypeLine::CREATURE.into(),
        subtypes: st,
        power: Some(PtValue::Fixed(power)),
        toughness: Some(PtValue::Fixed(toughness)),
        every_creature_type: changeling,
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars))
}

fn register_basic_land(reg: &mut CardRegistry, name_str: &str, subtype_str: &str) -> CardId {
    let name = reg.interner_mut().intern(name_str);
    let sub = reg.interner_mut().intern(subtype_str);
    let mut st = SubtypeSet::default();
    st.0.insert(sub);
    let chars = Characteristics {
        name,
        mana_cost: None,
        colors: ColorSet::new(),
        types: TypeLine::LAND.into(),
        subtypes: st,
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars))
}

fn register_gain_one_instant(reg: &mut CardRegistry, name_str: &str, cost: &str) -> CardId {
    let name = reg.interner_mut().intern(name_str);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse(cost).expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    fn gain_one(_s: &GameState, e: &StackEntry, _r: &CardRegistry) -> Vec<Effect> {
        vec![Effect::GainLife {
            player: e.controller,
            amount: 1,
        }]
    }
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "You gain 1 life.".into(),
        target_requirements: vec![],
        modal: None,
        effect: gain_one,
    }))
}

#[test]
fn merrow_reejerey_lord_pump_and_may_tap_or_untap() {
    let mut reg = CardRegistry::new();
    let reejerey_id = arcana_cards::lcc::merrow_reejerey::register(&mut reg);
    let merfolk_id = register_vanilla_creature(
        &mut reg,
        "Coral Merfolk",
        "{1}{U}",
        ColorSet::blue(),
        &["Merfolk"],
        2,
        1,
        false,
    );
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );

    let mut s = setup_main_phase(0);
    let reej = put_card(&mut s, &reg, 0, Zone::Battlefield, reejerey_id);
    let ally_mf = put_card(&mut s, &reg, 0, Zone::Battlefield, merfolk_id);
    let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_id);
    let hand_mf1 = put_card(&mut s, &reg, 0, Zone::Hand(0), merfolk_id);
    let hand_mf2 = put_card(&mut s, &reg, 0, Zone::Hand(0), merfolk_id);

    // Printed static lord pump via `.with_static` applies immediately without ETB trigger.
    assert_eq!(pt(&s, reej), Some((2, 2)));
    assert_eq!(pt(&s, ally_mf), Some((3, 2)));
    assert_eq!(pt(&s, opp_bear), Some((2, 2)));

    // Cast Merfolk #1 -> triggers Reejerey, target untapped opp_bear, accept -> taps it.
    add_mana(&mut s, 0, ManaColor::Blue, 2);
    let s = cast_card(s, &reg, hand_mf1);
    let s = answer_target_obj(s, &reg, opp_bear);
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);
    assert!(s.objects.get(opp_bear).unwrap().status.tapped);
    let mut s = pass_until_choice_or_stack_empty(s, &reg);

    // Cast Merfolk #2 -> target now-tapped opp_bear, accept -> untaps it!
    add_mana(&mut s, 0, ManaColor::Blue, 2);
    let s = cast_card(s, &reg, hand_mf2);
    let s = answer_target_obj(s, &reg, opp_bear);
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);
    assert!(!s.objects.get(opp_bear).unwrap().status.tapped);
}

#[test]
fn emeria_counts_only_plains_lands_not_changelings_and_may_reanimates() {
    let mut reg = CardRegistry::new();
    let emeria_id = arcana_cards::soc::emeria_the_sky_ruin::register(&mut reg);
    let plains_id = register_basic_land(&mut reg, "Plains", "Plains");
    let changeling_id = register_vanilla_creature(
        &mut reg,
        "Universal Automaton",
        "{1}",
        ColorSet::new(),
        &["Shapeshifter"],
        1,
        1,
        true,
    );
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );

    // Case 1: 6 Plains + 1 Changeling -> must NOT trigger Emeria on upkeep (pins Auditor 2 fix).
    let mut s = setup_phase(1, Phase::Ending, Step::End);
    put_card(&mut s, &reg, 0, Zone::Battlefield, emeria_id);
    for _ in 0..6 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, plains_id);
    }
    put_card(&mut s, &reg, 0, Zone::Battlefield, changeling_id);
    let gy_bear = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_id);
    put_card(&mut s, &reg, 0, Zone::Library(0), plains_id);
    put_card(&mut s, &reg, 1, Zone::Library(1), plains_id);

    let s = pass_until_step(s, &reg, Step::Upkeep);
    assert_eq!(s.turn.active_player, 0);
    assert!(
        s.stack.is_empty() && s.pending_choice.is_none(),
        "6 Plains + 1 Changeling must not trigger Emeria"
    );
    assert_eq!(s.objects.get(gy_bear).unwrap().zone, Zone::Graveyard(0));

    // Case 2: 7 Plains -> triggers Emeria on upkeep, asks target + May, reanimates on Yes.
    let mut s2 = setup_phase(1, Phase::Ending, Step::End);
    put_card(&mut s2, &reg, 0, Zone::Battlefield, emeria_id);
    for _ in 0..7 {
        put_card(&mut s2, &reg, 0, Zone::Battlefield, plains_id);
    }
    let gy_bear2 = put_card(&mut s2, &reg, 0, Zone::Graveyard(0), bear_id);
    put_card(&mut s2, &reg, 0, Zone::Library(0), plains_id);
    put_card(&mut s2, &reg, 1, Zone::Library(1), plains_id);

    let s2 = pass_until_step(s2, &reg, Step::Upkeep);
    assert!(matches!(
        s2.pending_choice.as_ref().map(|c| &c.kind),
        Some(ChoiceKind::ChooseTargets { .. })
    ));
    let s2 = answer_target_obj(s2, &reg, gy_bear2);
    let s2 = pass_until_choice_or_stack_empty(s2, &reg);
    let s2 = answer_yes_no(s2, &reg, true);
    assert!(
        s2.objects
            .iter()
            .any(|o| o.card_id == bear_id && o.zone == Zone::Battlefield && o.controller == 0),
        "Emeria must return Grizzly Bears to the battlefield on Yes"
    );
}

#[test]
fn aegis_sculptor_preserves_full_choice_past_32_subset_cap() {
    let mut reg = CardRegistry::new();
    let sculptor_id = arcana_cards::tdm::aegis_sculptor::register(&mut reg);
    let mut dummy_ids = Vec::new();
    for i in 0..10 {
        dummy_ids.push(register_basic_land(&mut reg, &format!("Land {i}"), "Island"));
    }

    let mut s = setup_phase(1, Phase::Ending, Step::End);
    let sculptor = put_card(&mut s, &reg, 0, Zone::Battlefield, sculptor_id);
    let mut gy = Vec::new();
    for &cid in &dummy_ids {
        gy.push(put_card(&mut s, &reg, 0, Zone::Graveyard(0), cid));
    }
    put_card(&mut s, &reg, 0, Zone::Library(0), dummy_ids[0]);
    put_card(&mut s, &reg, 1, Zone::Library(1), dummy_ids[0]);

    let s = pass_until_step(s, &reg, Step::Upkeep);
    assert_eq!(s.stack.len(), 1);
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);

    // Pick 1: with 10 distinct graveyard cards (C(10,2)=45 > 32), sequential
    // ChooseNFromZone(1, 1) must still offer all 10 cards instead of collapsing.
    let pick1_count = legal_actions(&s, &reg)
        .iter()
        .filter(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked },
                    ..
                } if picked.len() == 1
            )
        })
        .count();
    assert_eq!(pick1_count, 10, "all 10 graveyard cards must be selectable on pick 1");
    let s = answer_pick_card(s, &reg, gy[9]);

    let pick2_count = legal_actions(&s, &reg)
        .iter()
        .filter(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked },
                    ..
                } if picked.len() == 1
            )
        })
        .count();
    assert_eq!(pick2_count, 9, "all 9 remaining graveyard cards must be selectable on pick 2");
    let s = answer_pick_card(s, &reg, gy[8]);

    assert_eq!(
        counter_count(&s, sculptor, CounterKind::PlusOnePlusOne),
        1,
        "Aegis Sculptor must receive a +1/+1 counter after exiling two cards"
    );
    assert_eq!(
        s.objects.iter().filter(|o| o.zone == Zone::Exile).count(),
        2
    );
}

#[test]
fn quest_for_the_gemblades_triggers_on_lethal_combat_damage() {
    let mut reg = CardRegistry::new();
    let quest_id = arcana_cards::zen::quest_for_the_gemblades::register(&mut reg);
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );

    let mut s = setup_phase(0, Phase::Combat, Step::BeginCombat);
    let quest = put_card(&mut s, &reg, 0, Zone::Battlefield, quest_id);
    let atk = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_id);
    let blk = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_id);

    // Advance into DeclareAttackers and declare `atk` attacking player 1.
    let s = pass_until_step(s, &reg, Step::DeclareAttackers);
    let s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::DeclareAttackers { attackers }
                if attackers.len() == 1
                    && attackers[0].attacker == atk
                    && attackers[0].defending == DefendingEntity::Player(1)
            )
        },
        "DeclareAttackers(atk)",
    );

    // Advance into DeclareBlockers and declare `blk` blocking `atk`.
    let s = pass_until_step(s, &reg, Step::DeclareBlockers);
    let s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::DeclareBlockers { blockers }
                if blockers.len() == 1
                    && blockers[0].blocker == blk
                    && blockers[0].blocking == atk
            )
        },
        "DeclareBlockers(blk)",
    );

    // Advance into CombatDamageRegular: both 2/2 Bears deal lethal damage and die to SBA
    // before trigger collection — Quest for the Gemblades must STILL trigger!
    let s = pass_until_step(s, &reg, Step::CombatDamageRegular);
    assert_eq!(
        s.stack.len(),
        1,
        "Quest for the Gemblades must trigger on lethal combat damage to a creature (pins Auditor 4 fix)"
    );
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);
    assert_eq!(counter_count(&s, quest, CounterKind::Quest), 1);
}

#[test]
fn grazilaxx_batches_multi_attacker_combat_damage_to_one_draw() {
    let mut reg = CardRegistry::new();
    let graz_id = arcana_cards::clb::grazilaxx_illithid_scholar::register(&mut reg);
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );
    let island_id = register_basic_land(&mut reg, "Island", "Island");

    let mut s = setup_phase(0, Phase::Combat, Step::BeginCombat);
    put_card(&mut s, &reg, 0, Zone::Battlefield, graz_id);
    let a1 = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_id);
    let a2 = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_id);
    for _ in 0..4 {
        put_card(&mut s, &reg, 0, Zone::Library(0), island_id);
    }

    let s = pass_until_step(s, &reg, Step::DeclareAttackers);
    let s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::DeclareAttackers { attackers }
                if attackers.len() == 2
                    && attackers.iter().any(|d| d.attacker == a1)
                    && attackers.iter().any(|d| d.attacker == a2)
            )
        },
        "DeclareAttackers(a1, a2)",
    );
    let s = pass_until_step(s, &reg, Step::DeclareBlockers);
    let s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty()),
        "DeclareBlockers(none)",
    );
    let s = pass_until_step(s, &reg, Step::CombatDamageRegular);

    assert_eq!(
        s.stack.len(),
        1,
        "Two unblocked creatures hitting player 1 must queue exactly ONE Grazilaxx draw trigger"
    );
    let s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(
        s.objects.iter().filter(|o| o.zone == Zone::Hand(0)).count(),
        1,
        "Player 0 must draw exactly 1 card"
    );
}

#[test]
fn jeskai_ascendancy_pumps_untaps_and_may_loots() {
    let mut reg = CardRegistry::new();
    let asc_id = arcana_cards::s2x2::jeskai_ascendancy::register(&mut reg);
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );
    let opt_id = register_gain_one_instant(&mut reg, "Ping", "{U}");
    let island_id = register_basic_land(&mut reg, "Island", "Island");

    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, asc_id);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_id);
    s.objects.tap(bear);
    let spell = put_card(&mut s, &reg, 0, Zone::Hand(0), opt_id);
    let keep_card = put_card(&mut s, &reg, 0, Zone::Hand(0), island_id);
    put_card(&mut s, &reg, 0, Zone::Library(0), island_id);

    add_mana(&mut s, 0, ManaColor::Blue, 1);
    let s = cast_card(s, &reg, spell);
    let first = Catchup::new(false).missing(&s).expect("asked for the order of the two");
    let (s, _) = engine::step(s, first, &reg);
    assert_eq!(s.stack.len(), 3, "two Ascendancy triggers stacked above spell");

    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);
    let s = answer_pick_card(s, &reg, keep_card);
    let s = pass_until_choice_or_stack_empty(s, &reg);

    assert_eq!(pt(&s, bear), Some((3, 3)));
    assert!(!s.objects.get(bear).unwrap().status.tapped);
    assert_eq!(
        s.objects.iter().filter(|o| o.zone == Zone::Hand(0)).count(),
        1
    );
    assert_eq!(s.player(0).life, 21);
}

#[test]
fn retreat_to_coralhelm_modal_landfall_may_tap_creature() {
    let mut reg = CardRegistry::new();
    let retreat_id = arcana_cards::dsc::retreat_to_coralhelm::register(&mut reg);
    let island_id = register_basic_land(&mut reg, "Island", "Island");
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );

    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, retreat_id);
    let bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_id);
    let land = put_card(&mut s, &reg, 0, Zone::Hand(0), island_id);

    let s = play_land(s, &reg, land);
    let s = answer_trigger_mode(s, &reg, 0);
    let s = answer_target_obj(s, &reg, bear);
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);
    assert!(s.objects.get(bear).unwrap().status.tapped);
}

#[test]
fn creepy_puppeteer_intervening_if_survives_other_attacker_control_change() {
    let mut reg = CardRegistry::new();
    let pup_id = arcana_cards::vow::creepy_puppeteer::register(&mut reg);
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );

    let mut s = setup_phase(0, Phase::Combat, Step::BeginCombat);
    let pup = put_card(&mut s, &reg, 0, Zone::Battlefield, pup_id);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_id);

    let s = pass_until_step(s, &reg, Step::DeclareAttackers);
    let mut s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::DeclareAttackers { attackers }
                if attackers.len() == 2
                    && attackers.iter().any(|d| d.attacker == pup)
                    && attackers.iter().any(|d| d.attacker == bear)
            )
        },
        "DeclareAttackers(pup, bear)",
    );
    assert_eq!(s.stack.len(), 1);

    // Opponent steals `bear` while Puppeteer's trigger is on the stack!
    s.objects.get_mut(bear).unwrap().controller = 1;

    // CR 603.4 intervening-if ("if you attacked with exactly one other creature this combat")
    // MUST still hold (pins Auditor 2 fix).
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);
    assert_eq!(pt(&s, bear), Some((4, 3)));
}

#[test]
fn cartouche_of_strength_non_creature_host_still_asks_may_without_fighting() {
    let mut reg = CardRegistry::new();
    let cartouche_id = arcana_cards::akh::cartouche_of_strength::register(&mut reg);
    let bear_id = register_vanilla_creature(
        &mut reg,
        "Grizzly Bears",
        "{1}{G}",
        ColorSet::green(),
        &["Bear"],
        2,
        2,
        false,
    );

    let mut s = setup_main_phase(0);
    let host = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_id);
    let opp = put_card(&mut s, &reg, 1, Zone::Battlefield, bear_id);
    let cart = put_card(&mut s, &reg, 0, Zone::Hand(0), cartouche_id);
    add_mana(&mut s, 0, ManaColor::Green, 3);

    let s = cast_card_with_target(s, &reg, cart, host);
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let mut s = answer_target_obj(s, &reg, opp);

    // Turn `host` into a non-creature permanent still on the battlefield with printed P/T
    // (simulating a Theros God losing devotion in response).
    s.objects.get_mut(host).unwrap().characteristics.types = TypeLine::ENCHANTMENT.into();
    assert!(!s.is_creature_now(host));

    // CR 608.2d + CR 701.14b: May is still offered, and choosing Yes deals 0 fight damage!
    let s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(matches!(
        s.pending_choice.as_ref().map(|c| &c.kind),
        Some(ChoiceKind::YesNo { .. })
    ));
    let s = answer_yes_no(s, &reg, true);
    assert_eq!(s.objects.get(opp).unwrap().damage_marked, 0);
    assert_eq!(s.objects.get(host).unwrap().damage_marked, 0);
}

#[test]
fn quest_for_ancient_secrets_ignores_its_own_sacrifice() {
    let mut reg = CardRegistry::new();
    let quest_id = arcana_cards::zen::quest_for_ancient_secrets::register(&mut reg);
    let instant_id = register_gain_one_instant(&mut reg, "Healing Drop", "{U}");

    let mut s = setup_main_phase(0);
    let quest = put_card(&mut s, &reg, 0, Zone::Battlefield, quest_id);
    let instant = put_card(&mut s, &reg, 0, Zone::Hand(0), instant_id);
    s.objects
        .get_mut(quest)
        .unwrap()
        .add_counters(CounterKind::Quest, 4);
    add_mana(&mut s, 0, ManaColor::Blue, 1);

    // Another card reaching the graveyard triggers it and offers the fifth counter.
    let s = cast_card(s, &reg, instant);
    let s = pass_until_choice_or_stack_empty(s, &reg);
    let s = answer_yes_no(s, &reg, true);
    let s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(counter_count(&s, quest, CounterKind::Quest), 5);

    // "Put into your graveyard from anywhere" does not look back, so the Quest
    // sacrificed as a cost does not see itself go.
    let s = step_matching(
        s,
        &reg,
        |a| {
            matches!(
                a,
                Action::ActivateAbility { source: c, targets, .. }
                if *c == quest && targets.targets == vec![TargetChoice::Player(0)]
            )
        },
        "ActivateAbility(target self)",
    );
    assert_eq!(
        s.stack.len(),
        1,
        "only the shuffle ability is on the stack, not a trigger off its own sacrifice"
    );
    let s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.pending_choice.is_none() && s.stack.is_empty());
    assert!(!s.objects.iter().any(|o| o.zone == Zone::Graveyard(0)));
    assert_eq!(s.player(0).library_top_to_bottom.len(), 2);
}
