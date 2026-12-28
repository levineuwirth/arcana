// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nt: "gets +X/+X, where X is its power" with a power below zero. The
//! creature doesn't shrink: a negative result is used as zero (CR 107.1b).

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{seeded_subtype, ManaColor, SubtypeSet};
use arcana_core::zones::Zone;

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

/// Player 0's main phase, with three mana of each color.
fn table() -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 3, NULL_OBJECT_ID);
    }
    s
}

fn put(s: &mut GameState, zone: Zone, name: &str) -> ObjectId {
    let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(instantiate_card_object(catalog(), id, 0, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn pump(s: &mut GameState, id: ObjectId, power: i32, toughness: i32) {
    s.add_continuous_effect(ContinuousEffect::pump(id, id, power, toughness, Duration::EndOfTurn));
}

fn there(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) }

/// Pass, or answer what is asked with the only answer it has here.
fn go_on(s: GameState) -> GameState {
    let legal = legal_actions(&s, catalog());
    let a = legal.iter().find(|a| a.is_pass()).unwrap_or(&legal[0]).clone();
    step(s, a, catalog()).0
}

fn resolve(mut s: GameState) -> GameState {
    while !s.stack.is_empty() { s = go_on(s); }
    s
}

/// Cast or activate `card` at `target`.
fn use_at(s: GameState, card: ObjectId, target: ObjectId) -> GameState {
    let at = |t: &TargetSelection| matches!(t.targets[..],
        [TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id))] if id == target);
    let a = legal_actions(&s, catalog()).into_iter().find(|a| match a {
        Action::CastSpell { object_id, targets, .. } => *object_id == card && at(targets),
        Action::ActivateAbility { source, targets, .. } => *source == card && at(targets),
        _ => false,
    }).expect("it can be used at that");
    resolve(step(s, a, catalog()).0)
}

fn to_attackers(mut s: GameState) -> GameState {
    while !legal_actions(&s, catalog()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) { s = go_on(s); }
    s
}

/// What Grizzly Bears, a Hero this turn, gets from `card`, when the power or
/// toughness that is X is `less` than printed.
fn gained(card: &str, less: i32) -> (i32, i32) {
    let mut s = table();
    let bears = put(&mut s, Zone::Battlefield, "Grizzly Bears");
    let mut hero = SubtypeSet::default();
    hero.insert(seeded_subtype("Hero").unwrap());
    s.add_continuous_effect(ContinuousEffect::add_subtypes(bears, bears, hero, Duration::EndOfTurn));
    let spell = ["Fatal Frenzy", "Rush of Blood"].contains(&card);
    let source = put(&mut s, if spell { Zone::Hand(0) } else { Zone::Battlefield }, card);
    let size = |s: &GameState| (s.computed_power(bears).unwrap(), s.computed_toughness(bears).unwrap());
    // The Bears' own power is X for the spells and Nantuko Mentor.
    if spell || card == "Nantuko Mentor" { pump(&mut s, bears, -less, 0); }
    let before = size(&s);
    let s = match card {
        "Picard, Leading by Example" => {
            pump(&mut s, source, -less, 0);
            use_at(s, source, bears)
        }
        "War Machine, Legacy of Iron" => {
            pump(&mut s, source, -less, 0);
            to_attackers(s)
        }
        // It dies with its ability on the stack, which reads it as it last was.
        "Captain America, Wings of Freedom" => {
            let attack = Action::DeclareAttackers { attackers: vec![AttackerDeclaration {
                attacker: source, defending: DefendingEntity::Player(1) }] };
            let mut s = step(to_attackers(s), attack, catalog()).0;
            assert_eq!(s.stack.len(), 1);
            pump(&mut s, source, 0, -less);
            let s = resolve(s);
            assert_eq!(there(&s, source), less == 0);
            s
        }
        _ => use_at(s, source, bears),
    };
    assert!(there(&s, bears), "{card}: the Bears live");
    let after = size(&s);
    (after.0 - before.0, after.1 - before.1)
}

#[test]
fn an_amount_below_zero_is_zero() {
    let cards = [
        ("Rush of Blood", (2, 0)), ("Fatal Frenzy", (2, 0)), ("Nantuko Mentor", (2, 2)),
        ("Picard, Leading by Example", (2, 2)), ("War Machine, Legacy of Iron", (1, 0)),
        ("Captain America, Wings of Freedom", (1, 1)),
    ];
    let mut bad = Vec::new();
    for (card, printed) in cards {
        for (less, expected) in [(0, printed), (5, (0, 0))] {
            let got = std::panic::catch_unwind(|| gained(card, less));
            if got.as_ref().ok() != Some(&expected) { bad.push(format!("{card}, {less} less: {got:?}, not {expected:?}")); }
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

/// The rest of Fatal Frenzy happens: trample, and the sacrifice at the end step.
#[test]
fn fatal_frenzy_with_no_power_still_does_the_rest() {
    let mut s = table();
    let bears = put(&mut s, Zone::Battlefield, "Grizzly Bears");
    let spell = put(&mut s, Zone::Hand(0), "Fatal Frenzy");
    pump(&mut s, bears, -5, 0);
    let mut s = use_at(s, spell, bears);
    assert!(there(&s, bears) && s.has_keyword(bears, &KeywordAbility::Trample));
    while s.turn.step != Step::End { s = go_on(s); }
    assert!(!there(&resolve(s), bears));
}
