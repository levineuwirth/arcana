// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A token copy is created by the player whose spell or ability makes it, who
//! owns and controls it (CR 111.2; A1.5ek), and no permanent that enters goes on
//! triggering itself without end (A1.5ej).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use arcana_core::actions::Action;
use arcana_core::combat::CombatState;
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, card: CardId) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

fn put_named(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    put(s, reg, owner, zone, reg.card_id_by_name(name).expect("a registered card"))
}

/// Player 0's main phase, libraries stocked.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..30 { put_named(&mut s, reg, p, Zone::Library(p), "Llanowar Elves"); } }
    s.priority.give_to(0);
    s
}

/// Player 0 casts `card` from hand without paying for it.
fn cast_free(s: &mut GameState, reg: &CardRegistry, card: CardId) {
    let id = put(s, reg, 0, Zone::Hand(0), card);
    Effect::CastFromHandFree { player: 0, target: id }.execute(s);
}

fn settled(s: &GameState) -> bool { s.stack_is_empty() && s.pending_choice.is_none() }

/// Play on until nothing is left to resolve; `None` if that never comes.
/// `greedy` answers each choice with the newest object on offer, and otherwise
/// the first answer is taken.
fn settle(mut s: GameState, reg: &CardRegistry, greedy: bool) -> Option<GameState> {
    for n in 0..400 {
        if (n > 3 && settled(&s)) || s.is_game_over() { return Some(s); }
        let acts = legal_actions(&s, reg);
        let newest = greedy.then(|| acts.iter().rev().find(|a|
            !matches!(a, Action::ActivateAbility { .. } | Action::CastSpell { .. })
                && ["Object(", "picked: ["].iter().any(|k| format!("{a:?}").contains(k)))).flatten();
        let act = newest.or_else(|| acts.iter().find(|a| a.is_pass())).or_else(|| acts.first())
            .expect("an action").clone();
        s = engine::step(s, act, reg).0;
    }
    None
}

/// Who controls and who owns each token called `name`.
fn tokens(s: &GameState, reg: &CardRegistry, name: &str) -> Vec<(PlayerId, PlayerId)> {
    s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && reg.interner().resolve(o.characteristics.name) == Some(name))
        .map(|o| (o.controller, o.owner)).collect()
}

fn tokens_made(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::TokenCreated { .. })).count()
}

/// How many abilities have gone on the stack and resolved.
fn resolved(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::AbilityResolved { .. })).count()
}

#[test]
fn a_token_copy_belongs_to_the_player_who_makes_it() {
    let reg = registry();
    let card = |name: &str| reg.card_id_by_name(name).expect("a registered card");

    // A spell: player 0 copies player 1's creature.
    let mut s = table(&reg);
    put_named(&mut s, &reg, 1, Zone::Battlefield, "Savannah Lions");
    put_named(&mut s, &reg, 0, Zone::Hand(0), "Heat Shimmer");
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 3, 0);
    let cast = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { .. })).expect("Heat Shimmer is castable");
    let s = settle(engine::step(s, cast, &reg).0, &reg, false).unwrap();
    assert_eq!(tokens(&s, &reg, "Savannah Lions"), [(0, 0)], "Heat Shimmer");
    assert!(s.event_log.iter().any(|e| matches!(e, GameEvent::TokenCreated { controller: 0, .. })));

    // An activated ability: player 0 copies player 1's artifact.
    let mut s = table(&reg);
    put_named(&mut s, &reg, 0, Zone::Battlefield, "Cogwork Assembler");
    let ring = put_named(&mut s, &reg, 1, Zone::Battlefield, "Sol Ring");
    s.player_mut(0).mana_pool.add_mana(ManaColor::Colorless, 7, 0);
    let activate = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { .. })
            && format!("{a:?}").contains(&format!("Object({ring})"))).expect("it can copy the ring");
    let s = settle(engine::step(s, activate, &reg).0, &reg, false).unwrap();
    assert_eq!(tokens(&s, &reg, "Sol Ring"), [(0, 0)], "Cogwork Assembler");

    // A trigger: player 1's Faerie Artisans copies the creature player 0 casts.
    let mut s = table(&reg);
    put_named(&mut s, &reg, 1, Zone::Battlefield, "Faerie Artisans");
    cast_free(&mut s, &reg, card("Savannah Lions"));
    let s = settle(s, &reg, false).unwrap();
    assert_eq!(tokens(&s, &reg, "Savannah Lions"), [(1, 1)], "Faerie Artisans");

    // "That creature's controller creates a token", whoever's the Sovereign is.
    for (sovereign, lions) in [(1, 0), (0, 1)] {
        let mut s = table(&reg);
        put_named(&mut s, &reg, sovereign, Zone::Battlefield, "Bramble Sovereign");
        let id = put_named(&mut s, &reg, lions, Zone::Hand(lions), "Savannah Lions");
        s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        let s = settle(s, &reg, false).unwrap();
        assert_eq!(tokens(&s, &reg, "Savannah Lions"), [(lions, lions)], "player {sovereign}'s Sovereign");
    }
}

/// Both printings copy another attacker, once, when they enter from the hand
/// attacking, and otherwise do nothing.
#[test]
fn thousand_faced_shadow_copies_an_attacker_only_when_it_enters_attacking() {
    let reg = registry();
    for name in ["Thousand-Faced Shadow", "A-Thousand-Faced Shadow"] {
        // The last is put from its owner's hand under another player's control,
        // which is not "from your hand".
        for (from, controller, attacking, copies) in [(Zone::Hand(0), 0, true, 1),
            (Zone::Graveyard(0), 0, true, 0), (Zone::Hand(0), 0, false, 0), (Zone::Hand(1), 0, true, 0)]
        {
            let mut s = table(&reg);
            s.turn.phase = Phase::Combat;
            s.turn.step = Step::DeclareBlockers;
            s.combat = Some(CombatState::default());
            let lions = put_named(&mut s, &reg, 0, Zone::Hand(0), "Savannah Lions");
            Effect::PutOntoBattlefieldTappedAttacking { target: lions, controller: 0 }.execute(&mut s);
            let owner = if from == Zone::Hand(1) { 1 } else { 0 };
            let shadow = put_named(&mut s, &reg, owner, from, name);
            if attacking {
                Effect::PutOntoBattlefieldTappedAttacking { target: shadow, controller }.execute(&mut s);
            } else {
                s.move_object_to_zone(shadow, Zone::Battlefield, MoveCause::AbilityResolution);
            }
            let s = settle(s, &reg, false).expect("it settles");
            assert_eq!((tokens_made(&s), tokens(&s, &reg, "Savannah Lions").len()), (copies, copies),
                "{name}: from {from:?}, attacking {attacking}");
            assert_eq!(resolved(&s), copies, "{name}: from {from:?}, attacking {attacking}");
        }
    }
}

#[test]
fn ran_and_shaw_are_copied_once_when_cast_with_three_dragons_or_lessons() {
    let reg = registry();
    let ran = reg.card_id_by_name("Ran and Shaw").unwrap();
    for (cards, cast, copies) in [(3, true, 1), (2, true, 0), (3, false, 0)] {
        let mut s = table(&reg);
        for name in ["Shivan Dragon", "Cracked Earth Technique", "Shivan Dragon"].iter().take(cards) {
            put_named(&mut s, &reg, 0, Zone::Graveyard(0), name);
        }
        if cast { cast_free(&mut s, &reg, ran); } else {
            let id = put(&mut s, &reg, 0, Zone::Hand(0), ran);
            s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        }
        let s = settle(s, &reg, true).expect("it settles");
        assert_eq!(tokens_made(&s), copies, "{cards} cards, cast {cast}");
        assert_eq!(resolved(&s), copies, "{cards} cards, cast {cast}");
    }
}

/// A copy of a permanent spell enters as a token that was not cast (CR 707.10,
/// 707.10f), so only the original triggers; nor does a card put onto the
/// battlefield.
#[test]
fn a_copied_or_uncast_permanent_was_not_cast() {
    let reg = registry();
    let name = "Elvish Hydromancer";
    let mut s = table(&reg);
    cast_free(&mut s, &reg, reg.card_id_by_name(name).unwrap());
    let spell = s.objects.objects_in_zone(Zone::Stack).next().expect("on the stack").id;
    Effect::CopySpell { target: spell }.execute(&mut s);
    let s = settle(s, &reg, true).expect("it settles");
    assert_eq!(resolved(&s), 1, "only the spell that was cast");
    assert_eq!(tokens(&s, &reg, name).len(), 2, "the spell's copy, and the one it makes");

    let mut s = table(&reg);
    let id = put_named(&mut s, &reg, 0, Zone::Graveyard(0), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
    let s = settle(s, &reg, true).expect("it settles");
    assert_eq!((resolved(&s), tokens_made(&s)), (0, 0), "put onto the battlefield");
}

#[test]
fn a_wolf_is_no_ally_and_a_copy_was_not_kicked() {
    let reg = registry();
    for (name, entering, made) in [
        ("Turntimber Ranger", None, 1),
        ("Turntimber Ranger", Some("Hada Freeblade"), 2),
        ("Turntimber Ranger", Some("Savannah Lions"), 1),
        ("Elvish Hydromancer", None, 1),
    ] {
        let mut s = table(&reg);
        cast_free(&mut s, &reg, reg.card_id_by_name(name).unwrap());
        let mut s = settle(s, &reg, true).expect("it settles");
        if let Some(entering) = entering {
            cast_free(&mut s, &reg, reg.card_id_by_name(entering).unwrap());
            s = settle(s, &reg, true).expect("it settles");
        }
        assert_eq!(tokens_made(&s), made, "{name}, then {entering:?}");
    }
}

/// Every registered card enters, by being cast and by being put onto the
/// battlefield, on an empty board, and its triggers come to an end. One that does not freezes any game it is played in.
#[test]
fn every_card_settles_after_it_enters() {
    let reg = registry();
    let ids: Vec<CardId> = reg.iter().map(|(id, _)| id).collect();
    let (next, endless) = (AtomicUsize::new(0), Mutex::new(BTreeSet::new()));
    std::thread::scope(|scope| for _ in 0..8 {
        scope.spawn(|| while let Some(&card) = ids.get(next.fetch_add(1, Ordering::Relaxed)) {
            for (cast, greedy) in [(true, false), (true, true), (false, true)] {
                let mut s = table(&reg);
                if cast { cast_free(&mut s, &reg, card); } else {
                    let id = put(&mut s, &reg, 0, Zone::Hand(0), card);
                    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
                }
                if settle(s, &reg, greedy).is_none() {
                    let name = reg.get(card).unwrap().initial_characteristics().name;
                    endless.lock().unwrap().insert(reg.interner().resolve(name).unwrap_or("?").to_string());
                }
            }
        });
    });
    let endless = endless.into_inner().unwrap();
    assert!(ids.len() > 20_000);
    assert!(endless.is_empty(), "never settle: {endless:?}");
}
