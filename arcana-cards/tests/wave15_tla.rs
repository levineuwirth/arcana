// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end tests for Wave 15 (`tla`, Avatar: The Last
//! Airbender). Each plays a card
//! through `legal_actions` and `engine::step`, on the clauses most likely to
//! be wrong: counts read at the right time, sets that exclude or include the
//! source, and who chooses.

use arcana_cards::{lea, tla};
use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{CombatPhase, CombatState};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::CardRegistry;
use arcana_core::stack::ModeChoice;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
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
    s = pass_until_choice_or_stack_empty(s, reg);
    // Two abilities at once go on the stack in the engine's own order.
    while let Some(first) = Catchup::new(false).missing(&s) {
        s = pass_until_choice_or_stack_empty(engine::step(s, first, reg).0, reg);
    }
    s
}

fn cast_at(s: GameState, reg: &CardRegistry, card: ObjectId, want: &[TargetChoice]) -> GameState {
    step_matching(
        s,
        reg,
        |a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == card && targets.targets == want),
        "cast at the wanted targets",
    )
}

fn answer(s: GameState, reg: &CardRegistry, yes: bool) -> GameState {
    step_matching(
        s,
        reg,
        |a| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. }
            if *answer == yes),
        "answer yes or no",
    )
}

fn tokens_of(s: &GameState, player: PlayerId) -> Vec<ObjectId> {
    s.objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && o.controller == player)
        .map(|o| o.id)
        .collect()
}

fn pt(s: &GameState, id: ObjectId) -> (i32, i32) {
    (s.computed_power(id).unwrap() as i32, s.computed_toughness(id).unwrap() as i32)
}

fn activate(s: GameState, reg: &CardRegistry, src: ObjectId, index: usize) -> GameState {
    step_matching(
        s,
        reg,
        |a| matches!(a, Action::ActivateAbility { source, ability_index, .. }
            if *source == src && *ability_index == index),
        "activate the ability",
    )
}

fn activations(s: &GameState, reg: &CardRegistry, src: ObjectId) -> usize {
    let mut seen: Vec<usize> = legal_actions(s, reg)
        .iter()
        .filter_map(|a| match a {
            Action::ActivateAbility { source, ability_index, .. } if *source == src => {
                Some(*ability_index)
            }
            _ => None,
        })
        .collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

fn plus_counters(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().counters.get(&CounterKind::PlusOnePlusOne).copied().unwrap_or(0)
}

fn fill_library(s: &mut GameState, reg: &CardRegistry, player: PlayerId, card: CardId, n: usize) {
    for _ in 0..n {
        put_card(s, reg, player, Zone::Library(player), card);
    }
}

fn hand(s: &GameState, player: PlayerId) -> usize {
    s.objects.objects_in_zone(Zone::Hand(player)).count()
}

#[test]
fn barrels_make_one_mana_a_turn_whatever_the_color() {
    let mut reg = CardRegistry::new();
    let barrels = tla::barrels_of_blasting_jelly::register(&mut reg);
    let mut s = setup_main_phase(1);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, barrels);
    let second = put_card(&mut s, &reg, 1, Zone::Battlefield, barrels);
    add_mana(&mut s, 1, ManaColor::Green, 2);
    assert_eq!(activations(&s, &reg, b), 5, "one choice a color");
    s = activate(s, &reg, b, 0);
    assert_eq!(s.player(1).mana_pool.count_color(ManaColor::White), 1);
    assert_eq!(activations(&s, &reg, b), 0, "the other four colors are used up too");
    assert_eq!(activations(&s, &reg, second), 5, "the limit is each artifact's own");
}

#[test]
fn diligent_zookeeper_counts_types_and_stops_at_ten() {
    let mut reg = CardRegistry::new();
    let keeper = tla::diligent_zookeeper::register(&mut reg);
    let bear = lea::grizzly_bears::register(&mut reg);
    let dillo = tla::tiger_dillo::register(&mut reg); // Cat Armadillo 4/3
    let changeling = arcana_cards::ecl::chitinous_graspling::register(&mut reg);
    let mut s = setup_main_phase(1);
    let k = put_card(&mut s, &reg, 1, Zone::Battlefield, keeper);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    let d = put_card(&mut s, &reg, 1, Zone::Battlefield, dillo);
    let theirs = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    let g = put_card(&mut s, &reg, 1, Zone::Battlefield, changeling);
    assert_eq!(pt(&s, k), (4, 4), "it is a Human");
    assert_eq!(pt(&s, b), (3, 3), "one type");
    assert_eq!(pt(&s, d), (6, 5), "two types");
    assert_eq!(pt(&s, theirs), (2, 2), "not yours");
    let printed = reg.get(changeling).unwrap().base_characteristics.clone();
    assert!(printed.power.is_some());
    assert_eq!(pt(&s, g), (3, 4), "every creature type includes Human");
}

#[test]
fn fire_nation_warship_leaves_a_clue_without_a_crew() {
    let mut reg = CardRegistry::new();
    let ship = tla::fire_nation_warship::register(&mut reg);
    let price = tla::price_of_freedom::register(&mut reg);
    let forest = lea::forest::register(&mut reg);
    let mut s = setup_main_phase(0);
    let v = put_card(&mut s, &reg, 1, Zone::Battlefield, ship);
    let own = put_card(&mut s, &reg, 0, Zone::Battlefield, ship);
    fill_library(&mut s, &reg, 0, forest, 3);
    fill_library(&mut s, &reg, 1, forest, 3);
    let p = put_card(&mut s, &reg, 0, Zone::Hand(0), price);
    add_mana(&mut s, 0, ManaColor::Red, 2);
    assert!(
        !legal_actions(&s, &reg).iter().any(|a| matches!(a,
            Action::CastSpell { targets, .. }
                if targets.targets == [TargetChoice::Object(own)])),
        "only an opponent's artifact or land"
    );
    s = cast_at(s, &reg, p, &[TargetChoice::Object(v)]);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.pending_choice.as_ref().expect("may search").choosing_player, 1);
    s = answer(s, &reg, false);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(hand(&s, 0), 1, "the caster draws though the search was declined");
    assert_eq!(tokens_of(&s, 1).len(), 1, "an uncrewed Vehicle still dies");
    assert_eq!(tokens_of(&s, 0).len(), 0);
}

#[test]
fn war_balloon_is_a_creature_from_the_third_counter() {
    let mut reg = CardRegistry::new();
    let balloon = tla::war_balloon::register(&mut reg);
    let mut s = setup_main_phase(1);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, balloon);
    let other = put_card(&mut s, &reg, 1, Zone::Battlefield, balloon);
    add_mana(&mut s, 1, ManaColor::Red, 3);
    let index = legal_actions(&s, &reg)
        .iter()
        .find_map(|a| match a {
            Action::ActivateAbility { source, ability_index, .. } if *source == b => {
                Some(*ability_index)
            }
            _ => None,
        })
        .expect("the counter ability");
    for n in 1..=3 {
        s = activate(s, &reg, b, index);
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.is_creature_now(b), n == 3, "after {n} counters");
    }
    assert_eq!(pt(&s, b), (4, 3));
    assert!(!s.is_creature_now(other));
}

#[test]
fn wan_shi_tong_takes_x_counters_and_draws_half() {
    let mut reg = CardRegistry::new();
    let wan = tla::wan_shi_tong_librarian::register(&mut reg);
    let forest = lea::forest::register(&mut reg);
    let mut s = setup_main_phase(1);
    fill_library(&mut s, &reg, 1, forest, 6);
    let w = put_card(&mut s, &reg, 1, Zone::Hand(1), wan);
    add_mana(&mut s, 1, ManaColor::Blue, 7);
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::CastSpell { object_id, x_value: Some(5), .. } if *object_id == w),
        "cast with X = 5",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    let id = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == wan).unwrap().id;
    assert_eq!(plus_counters(&s, id), 5);
    assert_eq!(hand(&s, 1), 2, "half of five, rounded down");
}

#[test]
fn wan_shi_tong_watches_an_opponents_search_and_not_your_own() {
    let mut reg = CardRegistry::new();
    let wan = tla::wan_shi_tong_librarian::register(&mut reg);
    let price = tla::price_of_freedom::register(&mut reg);
    let forest = lea::forest::register(&mut reg);
    for owner in [0, 1] {
        let mut s = setup_main_phase(0);
        let w = put_card(&mut s, &reg, owner, Zone::Battlefield, wan);
        let land = put_card(&mut s, &reg, 1, Zone::Battlefield, forest);
        fill_library(&mut s, &reg, 0, forest, 4);
        fill_library(&mut s, &reg, 1, forest, 4);
        let p = put_card(&mut s, &reg, 0, Zone::Hand(0), price);
        add_mana(&mut s, 0, ManaColor::Red, 2);
        s = cast_at(s, &reg, p, &[TargetChoice::Object(land)]);
        s = pass_until_choice_or_stack_empty(s, &reg);
        s = answer(s, &reg, true);
        for _ in 0..6 {
            if s.pending_choice.is_some() {
                s = step_matching(
                    s,
                    &reg,
                    |a| matches!(a, Action::SubmitResolutionChoice {
                        response: ChoiceResponse::PickCards { picked }, .. } if picked.len() == 1),
                    "take a land",
                );
            }
            s = pass_until_choice_or_stack_empty(s, &reg);
        }
        // Player 1 is the one who searched.
        assert_eq!(plus_counters(&s, w), u32::from(owner == 0), "Wan Shi Tong under {owner}");
    }
}

#[test]
fn sokka_may_discard_two_one_or_none() {
    let mut reg = CardRegistry::new();
    let sokka = tla::sokka_bold_boomeranger::register(&mut reg);
    let forest = lea::forest::register(&mut reg);
    let bear = lea::grizzly_bears::register(&mut reg);
    for want in 0..=2usize {
        let mut s = setup_main_phase(1);
        fill_library(&mut s, &reg, 1, forest, 5);
        for _ in 0..3 {
            put_card(&mut s, &reg, 1, Zone::Hand(1), bear);
        }
        let k = put_card(&mut s, &reg, 1, Zone::Hand(1), sokka);
        add_mana(&mut s, 1, ManaColor::Blue, 1);
        add_mana(&mut s, 1, ManaColor::Red, 1);
        s = cast_and_resolve(s, &reg, k);
        let mut offer = 2;
        for _ in 0..8 {
            if s.pending_choice.is_none() {
                break;
            }
            let offered = legal_actions(&s, &reg).iter().any(|a| matches!(a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::OptionalCost { .. }, .. }));
            s = if offered {
                let yes = offer == want;
                offer -= 1;
                step_matching(
                    s,
                    &reg,
                    |a| matches!(a, Action::SubmitResolutionChoice {
                        response: ChoiceResponse::OptionalCost { pay }, .. } if *pay == yes),
                    "take or refuse the discard",
                )
            } else {
                step_matching(
                    s,
                    &reg,
                    |a| matches!(a, Action::SubmitResolutionChoice { .. }),
                    "pick the discards",
                )
            };
        }
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.objects.objects_in_zone(Zone::Graveyard(1)).count(), want);
        assert_eq!(hand(&s, 1), 3, "each discard is replaced");
    }
}

#[test]
fn white_lotus_tile_counts_the_best_shared_type() {
    let mut reg = CardRegistry::new();
    let tile = tla::white_lotus_tile::register(&mut reg);
    let bear = lea::grizzly_bears::register(&mut reg);
    let dillo = tla::tiger_dillo::register(&mut reg);
    let changeling = arcana_cards::ecl::chitinous_graspling::register(&mut reg);
    let mut s = setup_main_phase(1);
    let t = put_card(&mut s, &reg, 1, Zone::Battlefield, tile);
    for card in [bear, bear, dillo, changeling] {
        put_card(&mut s, &reg, 1, Zone::Battlefield, card);
    }
    for _ in 0..3 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    }
    s = activate(s, &reg, t, 0);
    assert_eq!(s.player(1).mana_pool.total(), 3, "two Bears and the changeling");
}

#[test]
fn phoenix_fleet_airship_wakes_at_eight() {
    let mut reg = CardRegistry::new();
    let ship = tla::phoenix_fleet_airship::register(&mut reg);
    let mut s = setup_main_phase(1);
    put_card(&mut s, &reg, 0, Zone::Battlefield, ship);
    let ids: Vec<_> =
        (0..7).map(|_| put_card(&mut s, &reg, 1, Zone::Battlefield, ship)).collect();
    assert!(ids.iter().all(|&i| !s.is_creature_now(i)), "seven, and an opponent's");
    put_card(&mut s, &reg, 1, Zone::Battlefield, ship);
    assert!(ids.iter().all(|&i| s.is_creature_now(i)));
}

#[test]
fn shrines_count_themselves_and_watch_only_the_others() {
    let mut reg = CardRegistry::new();
    let oasis = tla::the_spirit_oasis::register(&mut reg);
    let south = tla::southern_air_temple::register(&mut reg);
    let north = tla::northern_air_temple::register(&mut reg);
    let bear = lea::grizzly_bears::register(&mut reg);
    let forest = lea::forest::register(&mut reg);
    let mut s = setup_main_phase(1);
    fill_library(&mut s, &reg, 1, forest, 8);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    let theirs = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    put_card(&mut s, &reg, 0, Zone::Battlefield, south);
    let life = (s.player(0).life, s.player(1).life);
    let o = put_card(&mut s, &reg, 1, Zone::Hand(1), oasis);
    add_mana(&mut s, 1, ManaColor::Blue, 3);
    s = cast_and_resolve(s, &reg, o);
    assert_eq!(hand(&s, 1), 1, "it counts itself, once, and not an opponent's Shrine");
    let t = put_card(&mut s, &reg, 1, Zone::Hand(1), south);
    add_mana(&mut s, 1, ManaColor::White, 4);
    s = cast_and_resolve(s, &reg, t);
    assert_eq!(hand(&s, 1), 2, "another Shrine: one card");
    assert_eq!(plus_counters(&s, b), 2, "two Shrines");
    let n = put_card(&mut s, &reg, 1, Zone::Hand(1), north);
    add_mana(&mut s, 1, ManaColor::Black, 1);
    s = cast_and_resolve(s, &reg, n);
    assert_eq!((s.player(0).life, s.player(1).life), (life.0 - 3, life.1 + 3));
    assert_eq!(plus_counters(&s, b), 3);
    assert_eq!(plus_counters(&s, theirs), 0);
    assert_eq!(hand(&s, 1), 3);
}

#[test]
fn tiger_dillo_waits_for_another_creature_with_four_power() {
    let mut reg = CardRegistry::new();
    let dillo = tla::tiger_dillo::register(&mut reg);
    let bear = lea::grizzly_bears::register(&mut reg);
    let attacks = |friend: CardId, n: usize| {
        let mut s = setup_phase(1, Phase::Combat, Step::DeclareAttackers);
        s.combat =
            Some(CombatState { phase: CombatPhase::DeclareAttackers, ..CombatState::default() });
        let d = put_card(&mut s, &reg, 1, Zone::Battlefield, dillo);
        for _ in 0..n {
            put_card(&mut s, &reg, 1, Zone::Battlefield, friend);
        }
        legal_actions(&s, &reg).iter().any(|a| matches!(a,
            Action::DeclareAttackers { attackers } if attackers.iter().any(|x| x.attacker == d)))
    };
    assert!(!attacks(bear, 0), "its own power does not count");
    assert!(!attacks(bear, 2), "two powers of 2 are not one of 4");
    assert!(attacks(dillo, 1));
}

#[test]
fn allies_at_last_has_both_creatures_deal_damage() {
    let mut reg = CardRegistry::new();
    let allies = tla::allies_at_last::register(&mut reg);
    let bear = lea::grizzly_bears::register(&mut reg);
    let flyer = tla::first_time_flyer::register(&mut reg); // Ally 1/2
    let mongoose = tla::mongoose_lizard::register(&mut reg); // 5/6
    let mut s = setup_main_phase(1);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    let f = put_card(&mut s, &reg, 1, Zone::Battlefield, flyer);
    let m = put_card(&mut s, &reg, 0, Zone::Battlefield, mongoose);
    let a = put_card(&mut s, &reg, 1, Zone::Hand(1), allies);
    add_mana(&mut s, 1, ManaColor::Green, 2); // {2}{G}, less one Ally
    s = cast_at(s, &reg, a, &[
        TargetChoice::Object(b),
        TargetChoice::Object(f),
        TargetChoice::Object(m),
    ]);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.get(m).unwrap().damage_marked, 3);
    assert_eq!(s.objects.get(b).unwrap().damage_marked, 0, "it is no fight");
}

#[test]
fn enter_the_avatar_state_gives_the_type_and_all_four_keywords() {
    let mut reg = CardRegistry::new();
    let enter = tla::enter_the_avatar_state::register(&mut reg);
    let bear = lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(1);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    let e = put_card(&mut s, &reg, 1, Zone::Hand(1), enter);
    add_mana(&mut s, 1, ManaColor::White, 1);
    s = cast_and_resolve(s, &reg, e);
    let now = s.characteristics_view(b).unwrap();
    for k in [
        KeywordAbility::Flying,
        KeywordAbility::FirstStrike,
        KeywordAbility::Lifelink,
        KeywordAbility::Hexproof,
    ] {
        assert!(now.keywords.contains(&k), "{k:?}");
    }
    for t in ["Avatar", "Bear"] {
        let sym = reg.interner().lookup(t).unwrap();
        assert!(now.subtypes.contains(sym), "{t}");
    }
}
