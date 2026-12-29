// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nz: "Each creature you control assigns combat damage equal to its
//! toughness rather than its power", printed as a static ability. Which
//! creatures it is true of, in whose turn, and the damage they deal.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, registry().get(card).unwrap().initial_characteristics().clone()));
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

/// My first main phase, a library each, and the creatures of [`SIZES`] for
/// each player.
fn table() -> (GameState, [ObjectId; 6]) {
    let mut s = GameState::new(2, 7);
    (s.turn.phase, s.turn.step) = (Phase::PreCombatMain, Step::Main);
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..8 {
            let id = add(&mut s, "Forest", Zone::Library(p), p);
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    let ids = [0, 1].map(|p| SIZES.map(|(name, ..)| add(&mut s, name, Zone::Battlefield, p))).concat();
    (s, ids.try_into().unwrap())
}

const SIZES: [(&str, i32, i32); 3] = [("Phyrexian Walker", 0, 3), ("Runeclaw Bear", 2, 2), ("Goblin Piker", 2, 1)];

/// Pass, or give the first answer, until `until` holds.
fn go_on(mut s: GameState, until: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..400 {
        if until(&s) { return s }
        let legal = legal_actions(&s, registry());
        let a = legal.iter().find(|a| a.is_pass()).unwrap_or(&legal[0]).clone();
        s = step(s, a, registry()).0;
    }
    panic!("it never came")
}

fn next_main(s: &GameState) -> GameState {
    go_on(s.clone(), |now| now.turn.turn_number > s.turn.turn_number && now.turn.phase == Phase::PreCombatMain)
}

/// `attacker` attacks alone and `blocker`, if any, blocks it alone; the state
/// after combat.
fn fight(s: &GameState, attacker: ObjectId, blocker: Option<ObjectId>) -> GameState {
    let declares = |s: &GameState| legal_actions(s, registry()).into_iter().find(|a| match a {
        Action::DeclareAttackers { attackers } => attackers.len() == 1 && attackers[0].attacker == attacker,
        Action::DeclareBlockers { blockers } => blockers.iter().map(|b| b.blocker).eq(blocker),
        _ => false,
    });
    let mut s = s.clone();
    for _ in 0..2 {
        s = go_on(s, |s| declares(s).is_some());
        let a = declares(&s).unwrap();
        s = step(s, a, registry()).0;
    }
    go_on(s, |s| s.turn.phase == Phase::PostCombatMain)
}

/// What [`SIZES`] assigns, mine and then the opponent's: in my turn, and in
/// the opponent's.
const CARDS: [(&str, [i32; 6], [i32; 6]); 6] = [
    ("Memnite", [0, 2, 2, 0, 2, 2], [0, 2, 2, 0, 2, 2]),
    ("Baldin, Century Herdmaster", [3, 2, 1, 3, 2, 1], [0, 2, 2, 0, 2, 2]),
    ("Bedrock Tortoise", [3, 2, 2, 0, 2, 2], [3, 2, 2, 0, 2, 2]),
    ("Huatli, the Sun's Heart", [3, 2, 1, 0, 2, 2], [3, 2, 1, 0, 2, 2]),
    ("Streetwise Negotiator", [0, 2, 2, 0, 2, 2], [0, 2, 2, 0, 2, 2]),
    ("Tapestry Warden", [3, 2, 2, 0, 2, 2], [3, 2, 2, 0, 2, 2]),
];

#[test]
fn each_card_changes_the_damage_of_the_creatures_it_names() {
    let marked = |s: &GameState, id| s.objects.get(id).map(|o| o.damage_marked);
    for (name, in_mine, in_theirs) in CARDS {
        let (mut s, ids) = table();
        let card = add(&mut s, name, Zone::Battlefield, 0);
        let walls = [0, 1].map(|p| add(&mut s, "Wall of Stone", Zone::Battlefield, p));
        let theirs = next_main(&s);
        for (s, assigned, me) in [(&s, in_mine, 0), (&theirs, in_theirs, 1)] {
            assert_eq!(s.active_player(), me);
            assert_eq!(ids.map(|id| s.combat_damage_assigned(id)), assigned, "{name}, player {me}'s turn");
            for (id, (.., power, toughness)) in ids.into_iter().zip(SIZES.iter().chain(&SIZES)) {
                assert_eq!((s.computed_power(id), s.computed_toughness(id)), (Some(*power), Some(*toughness)), "{name}: no size changes");
            }
            // One of each player's creatures attacks and one blocks, against
            // walls that stay.
            let (attackers, blockers) = (3 * me as usize, 3 * (1 - me as usize));
            for i in 0..3 {
                let (attacker, blocker, amounts) = (ids[attackers + i], ids[blockers + i], [assigned[attackers + i], assigned[blockers + i]]);
                let [wall, other_wall] = [walls[1 - me as usize], walls[me as usize]];
                assert_eq!(fight(s, attacker, None).player(1 - me).life, 20 - amounts[0], "{name}");
                assert_eq!(marked(&fight(s, attacker, Some(wall)), wall), Some(amounts[0] as u32), "{name}");
                let mut s = s.clone();
                Effect::InstallContinuousEffect {
                    effect: ContinuousEffect::remove_keyword(other_wall, other_wall, KeywordAbility::Defender, Duration::EndOfTurn),
                }.execute(&mut s);
                assert_eq!(marked(&fight(&s, other_wall, Some(blocker)), other_wall), Some(amounts[1] as u32), "{name}, blocking");
            }
        }
        // The card itself.
        let own = [0, 7, 6, 0, 2, 4][CARDS.iter().position(|c| c.0 == name).unwrap()];
        if name != "Memnite" { assert_eq!(s.combat_damage_assigned(card), own, "{name}"); }

        // Gone, or without its abilities, it says nothing.
        let mut gone = s.clone();
        Effect::DestroyPermanent { target: card }.execute(&mut gone);
        let mut blank = s.clone();
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::lose_all_abilities(card, card, Duration::EndOfTurn),
        }.execute(&mut blank);
        for s in [gone, blank] { assert_eq!(ids.map(|id| s.combat_damage_assigned(id)), CARDS[0].1, "{name}"); }
    }
}

/// "With toughness greater than its power" is asked again as sizes change.
#[test]
fn a_creature_with_the_greater_power_assigns_its_power() {
    for name in ["Bedrock Tortoise", "Tapestry Warden"] {
        let (mut s, ids) = table();
        add(&mut s, name, Zone::Battlefield, 0);
        let pump = |s: &GameState, power, toughness| {
            let mut s = s.clone();
            Effect::Pump { target: ids[0], power, toughness, duration: Duration::EndOfTurn, keywords: Vec::new() }.execute(&mut s);
            s.combat_damage_assigned(ids[0])
        };
        assert_eq!([pump(&s, 1, 0), pump(&s, 4, 0), pump(&s, 0, 2), pump(&s, 3, 0)], [3, 4, 5, 3], "{name}");
    }
}

/// "During your turn, creatures you control have hexproof."
#[test]
fn bedrock_tortoise_gives_hexproof_in_your_turn() {
    let (mut s, ids) = table();
    let tortoise = add(&mut s, "Bedrock Tortoise", Zone::Battlefield, 0);
    let bolts = [0, 1].map(|p| add(&mut s, "Lightning Bolt", Zone::Hand(p), p));
    let aimed = |s: &GameState, p: PlayerId| {
        let mut s = go_on(s.clone(), |s| s.priority_player() == p && s.pending_choice.is_none());
        s.player_mut(p).mana_pool.add_mana(ManaColor::Red, 1, NULL_OBJECT_ID);
        let all = legal_actions(&s, registry());
        [ids[0], tortoise, ids[3]].map(|id| all.iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == bolts[p as usize] && format!("{:?}", targets.targets).contains(&format!("Object({id})")))))
    };
    assert_eq!((aimed(&s, 0), aimed(&s, 1)), ([true; 3], [false, false, true]));
    let theirs = next_main(&s);
    assert_eq!((aimed(&theirs, 0), aimed(&theirs, 1)), ([true; 3], [true; 3]));
}

/// Backup 1: the counter on any creature, and the ability until end of turn
/// if it is another one.
#[test]
fn streetwise_negotiator_backs_up_another_creature() {
    let (mut s, ids) = table();
    let card = add(&mut s, "Streetwise Negotiator", Zone::Hand(0), 0);
    for _ in 0..2 { s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 1, NULL_OBJECT_ID); }
    let cast = legal_actions(&s, registry()).into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card)).unwrap();
    let there = |s: &GameState| s.objects_in_zone(Zone::Battlefield).find(|o| o.id > card || o.id == card).map(|o| o.id);
    let s = go_on(step(s, cast, registry()).0, |s| there(s).is_some() && s.pending_choice.is_some());
    let me = there(&s).unwrap();
    let at = |id: ObjectId| {
        let a = legal_actions(&s, registry()).into_iter().find(|a| format!("{a:?}").contains(&format!("{:?}", TargetChoice::Object(id)))).unwrap();
        go_on(step(s.clone(), a, registry()).0, |s| s.stack_is_empty() && s.pending_choice.is_none())
    };
    for (id, now, later) in [(me, 3, 3), (ids[0], 4, 1), (ids[3], 4, 1)] {
        let after = at(id);
        assert_eq!(after.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);
        assert_eq!(after.combat_damage_assigned(id), now);
        assert_eq!(after.combat_damage_assigned(me), if id == me { 3 } else { 2 });
        let next = next_main(&after);
        assert_eq!((next.combat_damage_assigned(id), next.combat_damage_assigned(me)), (later, if id == me { 3 } else { 2 }));
    }
}
