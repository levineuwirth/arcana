// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end tests for Wave 14 (`ecl`, Lorwyn Eclipsed). Each plays a card
//! through `legal_actions` and `engine::step`, on the clauses most likely to
//! be wrong: counts read at the right time, sets that exclude or include the
//! source, and who chooses.

use arcana_cards::ecl;
use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{CombatPhase, CombatState};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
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
    pass_until_choice_or_stack_empty(s, reg)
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

fn can_cast(s: &GameState, reg: &CardRegistry, card: ObjectId) -> bool {
    legal_actions(s, reg)
        .iter()
        .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card))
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

#[test]
fn moon_vigil_adherents_count_your_creatures_and_your_dead_creatures() {
    let mut reg = CardRegistry::new();
    let moon = ecl::moon_vigil_adherents::register(&mut reg);
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let forest = arcana_cards::lea::forest::register(&mut reg);
    // Seat 1, so nothing can pass by assuming player 0.
    let mut s = setup_main_phase(1);
    let hand = put_card(&mut s, &reg, 1, Zone::Hand(1), moon);
    add_mana(&mut s, 1, ManaColor::Green, 4);
    s = cast_and_resolve(s, &reg, hand);
    let m = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == moon)
        .expect("counts itself, so a 0/0 survives").id;
    assert_eq!(pt(&s, m), (1, 1));
    let ally = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    put_card(&mut s, &reg, 1, Zone::Graveyard(1), bear);
    put_card(&mut s, &reg, 1, Zone::Graveyard(1), forest);
    put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear);
    assert_eq!(pt(&s, m), (3, 3), "itself, one ally, one creature card in its own graveyard");
    assert_eq!(pt(&s, ally), (2, 2), "the bonus is its own");
}

#[test]
fn doran_discounts_only_creatures_with_more_toughness_than_power() {
    let mut reg = CardRegistry::new();
    let doran = ecl::doran_besieged_by_time::register(&mut reg);
    let wide = ecl::adept_watershaper::register(&mut reg); // {2}{W} 3/4
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg); // {1}{G} 2/2
    let mut s = setup_main_phase(0);
    let w = put_card(&mut s, &reg, 0, Zone::Hand(0), wide);
    let b = put_card(&mut s, &reg, 0, Zone::Hand(0), bear);
    let mut one_green = s.clone();
    add_mana(&mut s, 0, ManaColor::White, 2);
    assert!(!can_cast(&s, &reg, w), "three mana without Doran");
    put_card(&mut s, &reg, 0, Zone::Battlefield, doran);
    assert!(can_cast(&s, &reg, w), "3/4 costs one less");
    put_card(&mut one_green, &reg, 0, Zone::Battlefield, doran);
    add_mana(&mut one_green, 0, ManaColor::Green, 1);
    assert!(!can_cast(&one_green, &reg, b), "2/2 is not discounted");
}

#[test]
fn doran_pumps_an_attacker_by_the_difference() {
    let mut reg = CardRegistry::new();
    let doran = ecl::doran_besieged_by_time::register(&mut reg);
    let mut s = setup_phase(0, Phase::Combat, Step::DeclareAttackers);
    s.combat = Some(CombatState { phase: CombatPhase::DeclareAttackers, ..CombatState::default() });
    let d = put_card(&mut s, &reg, 0, Zone::Battlefield, doran);
    s = step_matching(
        s,
        &reg,
        |a| matches!(a, Action::DeclareAttackers { attackers }
            if attackers.len() == 1 && attackers[0].attacker == d),
        "attack with Doran",
    );
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(pt(&s, d), (5, 10), "0/5 gets +5/+5");
}

#[test]
fn glen_elendras_answer_counters_only_opposing_spells() {
    let mut reg = CardRegistry::new();
    let glen = ecl::glen_elendra_s_answer::register(&mut reg);
    let bolt = arcana_cards::lea::lightning_bolt::register(&mut reg);
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(1);
    let mine = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    let theirs = put_card(&mut s, &reg, 1, Zone::Hand(1), bolt);
    let own = put_card(&mut s, &reg, 0, Zone::Hand(0), bolt);
    let g = put_card(&mut s, &reg, 0, Zone::Hand(0), glen);
    add_mana(&mut s, 1, ManaColor::Red, 1);
    add_mana(&mut s, 0, ManaColor::Red, 1);
    add_mana(&mut s, 0, ManaColor::Blue, 4);
    s = cast_at(s, &reg, theirs, &[TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(mine))]);
    s = pass_once(s, &reg);
    s = cast_at(s, &reg, own, &[TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))]);
    let life = s.player(1).life;
    s = step_matching(s, &reg,
        |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == g), "cast the Answer");
    s = pass_until_choice_or_stack_empty(s, &reg);
    let f = tokens_of(&s, 0);
    assert_eq!(f.len(), 1, "one opposing spell, one Faerie; your own Bolt is left alone");
    assert_eq!(pt(&s, f[0]), (1, 1));
    assert!(s.has_keyword(f[0], &KeywordAbility::Flying));
    assert!(s.objects.get(mine).is_some_and(|o| o.zone == Zone::Battlefield), "their Bolt was countered");
    assert_eq!(s.player(1).life, life - 3, "your Bolt resolved");
}

#[test]
fn brigids_command_pumps_before_the_fight_and_copies_the_kithkin() {
    let mut reg = CardRegistry::new();
    let command = ecl::brigid_s_command::register(&mut reg);
    let changeling = ecl::chitinous_graspling::register(&mut reg); // 3/4, every creature type
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    for (modes, pumped) in [(vec![2usize, 3], true), (vec![0, 1], false)] {
        let mut s = setup_main_phase(0);
        let mine = put_card(&mut s, &reg, 0, Zone::Battlefield, changeling);
        let plain = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
        let foe = put_card(&mut s, &reg, 1, Zone::Battlefield, changeling);
        s.objects.get_mut(foe).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1); // 4/5
        let c = put_card(&mut s, &reg, 0, Zone::Hand(0), command);
        add_mana(&mut s, 0, ManaColor::Green, 2);
        add_mana(&mut s, 0, ManaColor::White, 1);
        let want = if pumped {
            vec![TargetChoice::Object(mine), TargetChoice::Object(mine), TargetChoice::Object(foe)]
        } else {
            vec![TargetChoice::Object(mine), TargetChoice::Player(1)]
        };
        if !pumped {
            assert!(!legal_actions(&s, &reg).iter().any(|a| matches!(a,
                Action::CastSpell { object_id, modes: m, targets, .. } if *object_id == c
                    && m == &vec![ModeChoice::new(modes.clone())]
                    && targets.targets[0] == TargetChoice::Object(plain))), "a Bear is no Kithkin");
        }
        s = step_matching(s, &reg, |a| matches!(a,
            Action::CastSpell { object_id, modes: m, targets, .. } if *object_id == c
                && m == &vec![ModeChoice::new(modes.clone())] && targets.targets == want), "cast the Command");
        s = pass_until_choice_or_stack_empty(s, &reg);
        if pumped {
            assert!(!s.objects.objects_in_zone(Zone::Battlefield).any(|o| o.id == foe),
                "six damage kills a 4/5, three would not");
            assert_eq!(s.objects.get(mine).unwrap().damage_marked, 4, "a 6/7 survives four");
        } else {
            let copy = tokens_of(&s, 0);
            assert_eq!(copy.len(), 1);
            assert_eq!(pt(&s, copy[0]), (3, 4));
            let given = tokens_of(&s, 1);
            assert_eq!(given.len(), 1, "target player creates the Kithkin");
            assert_eq!(pt(&s, given[0]), (1, 1));
        }
    }
}

#[test]
fn nameless_inversion_takes_the_types_as_well() {
    let mut reg = CardRegistry::new();
    let inversion = ecl::nameless_inversion::register(&mut reg);
    let changeling = ecl::chitinous_graspling::register(&mut reg); // 3/4
    let berserker = ecl::boneclub_berserker::register(&mut reg); // +2/+0 for each other Goblin
    let mut s = setup_main_phase(0);
    let c = put_card(&mut s, &reg, 0, Zone::Battlefield, changeling);
    let g = put_card(&mut s, &reg, 0, Zone::Battlefield, berserker);
    assert_eq!(pt(&s, g), (4, 4), "a changeling is a Goblin; the Berserker does not count itself");
    let i = put_card(&mut s, &reg, 0, Zone::Hand(0), inversion);
    add_mana(&mut s, 0, ManaColor::Black, 2);
    s = cast_at(s, &reg, i, &[TargetChoice::Object(c)]);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(pt(&s, c), (6, 1));
    assert_eq!(pt(&s, g), (2, 4), "no longer a Goblin");
}

#[test]
fn swat_away_lets_the_owner_choose_top_or_bottom() {
    let mut reg = CardRegistry::new();
    let swat = ecl::swat_away::register(&mut reg);
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let forest = arcana_cards::lea::forest::register(&mut reg);
    for top in [true, false] {
        let mut s = setup_main_phase(0);
        put_card(&mut s, &reg, 1, Zone::Library(1), forest);
        let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
        s.objects.get_mut(b).unwrap().controller = 0; // stolen: the owner still chooses
        let c = put_card(&mut s, &reg, 0, Zone::Hand(0), swat);
        add_mana(&mut s, 0, ManaColor::Blue, 4);
        s = cast_at(s, &reg, c, &[TargetChoice::Object(b)]);
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(s.pending_choice.as_ref().expect("asked").choosing_player, 1);
        s = answer(s, &reg, top);
        let lib = &s.player(1).library_top_to_bottom;
        assert_eq!(lib.len(), 2);
        assert_eq!(s.objects.get(lib[if top { 0 } else { 1 }]).unwrap().card_id, bear);
    }
}

#[test]
fn swat_away_can_target_a_spell_but_not_itself() {
    let mut reg = CardRegistry::new();
    let swat = ecl::swat_away::register(&mut reg);
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(1);
    let b = put_card(&mut s, &reg, 1, Zone::Hand(1), bear);
    let c = put_card(&mut s, &reg, 0, Zone::Hand(0), swat);
    add_mana(&mut s, 1, ManaColor::Green, 2);
    add_mana(&mut s, 0, ManaColor::Blue, 4);
    s = step_matching(s, &reg, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b), "cast a Bear");
    s = pass_once(s, &reg);
    s = step_matching(s, &reg, |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == c && targets.targets.len() == 1
            && targets.targets[0] != TargetChoice::Object(c)), "Swat the spell");
    s = pass_until_choice_or_stack_empty(s, &reg);
    s = answer(s, &reg, true);
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(!s.objects.objects_in_zone(Zone::Battlefield).any(|o| o.card_id == bear), "it never resolved");
    assert_eq!(s.player(1).library_top_to_bottom.len(), 1);
}

#[test]
fn wanderwine_farewell_asks_for_a_merfolk_after_the_return() {
    let mut reg = CardRegistry::new();
    let farewell = ecl::wanderwine_farewell::register(&mut reg);
    let merfolk = ecl::adept_watershaper::register(&mut reg);
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    for (keep, expect) in [(true, 2), (false, 0)] {
        let mut s = setup_main_phase(0);
        let m = put_card(&mut s, &reg, 0, Zone::Battlefield, merfolk);
        let a = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
        let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
        let c = put_card(&mut s, &reg, 0, Zone::Hand(0), farewell);
        add_mana(&mut s, 0, ManaColor::Blue, 7);
        let pair = if keep { [a, b] } else { [m, a] };
        s = step_matching(s, &reg, |x| matches!(x, Action::CastSpell { object_id, targets, .. }
            if *object_id == c && targets.targets.len() == 2
                && pair.iter().all(|p| targets.targets.contains(&TargetChoice::Object(*p)))), "return two");
        s = pass_until_choice_or_stack_empty(s, &reg);
        assert_eq!(tokens_of(&s, 0).len(), expect, "keep the Merfolk: {keep}");
    }
}

#[test]
fn sapling_nursery_has_affinity_landfall_and_an_exile_cost() {
    let mut reg = CardRegistry::new();
    let nursery = ecl::sapling_nursery::register(&mut reg);
    let forest = arcana_cards::lea::forest::register(&mut reg);
    let island = arcana_cards::lea::island::register(&mut reg);
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);
    let mut forests = Vec::new();
    for _ in 0..3 {
        let f = put_card(&mut s, &reg, 0, Zone::Battlefield, forest);
        s.objects.get_mut(f).unwrap().status.tapped = true;
        forests.push(f);
    }
    let n = put_card(&mut s, &reg, 0, Zone::Hand(0), nursery);
    add_mana(&mut s, 0, ManaColor::Green, 4);
    assert!(!can_cast(&s, &reg, n), "eight less three Forests is five");
    add_mana(&mut s, 0, ManaColor::Green, 1);
    s = cast_and_resolve(s, &reg, n);
    let land = put_card(&mut s, &reg, 0, Zone::Hand(0), island);
    s = step_matching(s, &reg, |a| matches!(a, Action::PlayLand { .. }), "play the Island");
    let _ = land;
    s = pass_until_choice_or_stack_empty(s, &reg);
    let t = tokens_of(&s, 0);
    assert_eq!(t.len(), 1);
    assert_eq!(pt(&s, t[0]), (3, 4));
    assert!(s.has_keyword(t[0], &KeywordAbility::Reach));
    let other = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    let on = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == nursery).unwrap().id;
    add_mana(&mut s, 0, ManaColor::Green, 2);
    s = step_matching(s, &reg, |a| matches!(a, Action::ActivateAbility { source, .. } if *source == on), "exile it");
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert!(s.objects.objects_in_zone(Zone::Exile).any(|o| o.card_id == nursery));
    assert!(s.has_keyword(t[0], &KeywordAbility::Indestructible));
    assert!(s.has_keyword(forests[0], &KeywordAbility::Indestructible));
    assert!(!s.has_keyword(other, &KeywordAbility::Indestructible), "a Bear is neither");
}

#[test]
fn perfect_intimidation_does_both_and_the_opponent_picks_the_cards() {
    let mut reg = CardRegistry::new();
    let intimidation = ecl::perfect_intimidation::register(&mut reg);
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = setup_main_phase(0);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    s.objects.get_mut(b).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
    s.objects.get_mut(b).unwrap().add_counters(CounterKind::Stun, 1);
    for _ in 0..3 { put_card(&mut s, &reg, 1, Zone::Hand(1), bear); }
    let c = put_card(&mut s, &reg, 0, Zone::Hand(0), intimidation);
    add_mana(&mut s, 0, ManaColor::Black, 4);
    s = step_matching(s, &reg, |a| matches!(a, Action::CastSpell { object_id, modes, .. }
        if *object_id == c && modes == &vec![ModeChoice::new(vec![0, 1])]), "cast with both modes");
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.pending_choice.as_ref().expect("a pick").choosing_player, 1);
    s = step_matching(s, &reg, |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::PickCards { picked }, .. } if picked.len() == 2), "exile two");
    s = pass_until_choice_or_stack_empty(s, &reg);
    assert_eq!(s.objects.objects_in_zone(Zone::Hand(1)).count(), 1);
    assert_eq!(s.objects.objects_in_zone(Zone::Exile).count(), 2);
    assert!(s.objects.get(b).unwrap().counters.values().all(|n| *n == 0), "every kind of counter");
}

#[test]
fn rime_chill_costs_less_for_each_color_you_control() {
    let mut reg = CardRegistry::new();
    let chill = ecl::rime_chill::register(&mut reg); // {6}{U}
    let bear = arcana_cards::lea::grizzly_bears::register(&mut reg); // green
    let doran = ecl::doran_besieged_by_time::register(&mut reg); // white, black and green
    let mut s = setup_main_phase(0);
    let c = put_card(&mut s, &reg, 0, Zone::Hand(0), chill);
    put_card(&mut s, &reg, 0, Zone::Library(0), bear);
    put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    put_card(&mut s, &reg, 0, Zone::Battlefield, doran);
    let foe = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    add_mana(&mut s, 0, ManaColor::Blue, 3);
    assert!(!can_cast(&s, &reg, c), "three colors, not four: green counts once");
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    s = cast_at(s, &reg, c, &[TargetChoice::Object(foe)]);
    s = pass_until_choice_or_stack_empty(s, &reg);
    let f = s.objects.get(foe).unwrap();
    assert!(f.status.tapped);
    assert_eq!(f.count_counters(CounterKind::Stun), 1);
    assert_eq!(s.objects.objects_in_zone(Zone::Hand(0)).count(), 1, "drew a card");
}
