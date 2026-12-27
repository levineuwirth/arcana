// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A continuous effect keeps its own controller (A1.5lz).
//!
//! An effect whose filter says "you" or "your opponents" used to ask its
//! source who that was. A spell that has resolved is a new object in the
//! graveyard (CR 400.7), and a permanent may be sacrificed for the ability
//! that made the effect, so the effect of either answered for nobody and did
//! nothing: "creatures can't block this turn" stopped no block once the spell
//! had left the stack. The effect is now the player's who controlled the
//! spell or ability as it resolved ([`GameState::effect_controller`]).
//!
//! Each spell is cast and resolved, never read from its effect function: the
//! fault is in what happens after the spell has gone. Each is cast from
//! both seats, since "you" is the caster.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::KeywordAbility;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaCostComponent as Pip, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// The main phase of `me`, who has Grizzly Bears, as the other player has.
/// Each has three cards to draw.
fn board(me: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = me;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(me);
    for p in 0..2 {
        for _ in 0..3 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    let mine = put(&mut s, me, Zone::Battlefield, "Grizzly Bears");
    let theirs = put(&mut s, 1 - me, Zone::Battlefield, "Grizzly Bears");
    (s, mine, theirs)
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

/// Exactly the mana of `cost`, in the pool of `me`.
fn pay_for(s: &mut GameState, me: PlayerId, cost: &str) {
    for pip in &ManaCost::parse(cost).expect("a cost").components {
        let (color, n) = match pip {
            Pip::Generic(n) => (ManaColor::Colorless, *n),
            Pip::Colored(Color::Red) => (ManaColor::Red, 1),
            Pip::Colored(Color::Green) => (ManaColor::Green, 1),
            Pip::Colored(Color::White) => (ManaColor::White, 1),
            other => panic!("not paid for here: {other:?}"),
        };
        for _ in 0..n { s.player_mut(me).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
}

/// Players pass until the stack is empty or somebody is asked something.
fn resolve(mut s: GameState) -> GameState {
    for _ in 0..20 {
        if s.stack.is_empty() || s.pending_choice.is_some() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("the stack never emptied: {:?}", s.stack);
}

/// `me` casts `name` from hand at `at`, and it resolves: the card is in the
/// graveyard as a new object by the time anything is asked of its effect.
fn cast(mut s: GameState, me: PlayerId, name: &str, cost: &str, at: &[TargetChoice]) -> GameState {
    let spell = put(&mut s, me, Zone::Hand(me), name);
    let printed = s.objects.get(spell).unwrap().characteristics.name;
    pay_for(&mut s, me, cost);
    let s = resolve(act(s, "the spell", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets == at)));
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "{name} resolved");
    assert!(s.objects.get(spell).is_none(), "{name} left the stack as a new object");
    assert!(s.objects.objects_in_zone(Zone::Graveyard(me)).any(|o| o.characteristics.name == printed),
        "{name} is in its caster's graveyard");
    s
}

/// The game goes on, nobody attacking or blocking, until the next turn has
/// begun: this turn's cleanup step is over (CR 514.2).
fn next_turn(mut s: GameState) -> GameState {
    let turn = s.turn.turn_number;
    for _ in 0..60 {
        if s.turn.turn_number != turn { return s; }
        let legal = legal_actions(&s, reg());
        let action = legal.iter().find(|a| a.is_pass())
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
            .unwrap_or_else(|| panic!("nothing to do in {:?}: {legal:?}", s.turn.step))
            .clone();
        s = step(s, action, reg()).0;
    }
    panic!("the turn never ended: {:?}", s.turn.step);
}

/// Intimidation Bolt: "Intimidation Bolt deals 3 damage to target creature.
/// Other creatures can't attack this turn." The same fault on the attacking
/// side: after the instant has resolved no other creature may attack, one
/// that arrives later included, and next turn they may.
#[test]
fn intimidation_bolt_stops_the_other_attackers() {
    for me in [0, 1] {
        let (mut s, mine, theirs) = board(me);
        let big = put(&mut s, me, Zone::Battlefield, "Colossal Dreadmaw");
        let mut s = cast(s, me, "Intimidation Bolt", "{1}{R}{W}", &[TargetChoice::Object(big)]);
        let late = put(&mut s, me, Zone::Battlefield, "Grizzly Bears");
        assert_eq!([mine, theirs, late].map(|id| s.cant_attack(id)), [true; 3], "seat {me}");
        let s = next_turn(s);
        assert_eq!([mine, theirs, late].map(|id| s.cant_attack(id)), [false; 3], "seat {me}: over at cleanup");
    }
}

/// Inspiring Call: "Draw a card for each creature you control with a +1/+1
/// counter on it. Those creatures gain indestructible until end of turn."
/// Another effect that asked the resolved spell who "you" was: the creature
/// with the counter is indestructible after the spell has gone, and the other
/// player's creature with a counter is not.
#[test]
fn inspiring_call_protects_after_it_has_resolved() {
    for me in [0, 1] {
        let (mut s, mine, theirs) = board(me);
        for id in [mine, theirs] {
            s.objects.get_mut(id).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        }
        let s = cast(s, me, "Inspiring Call", "{2}{G}", &[]);
        assert_eq!([mine, theirs].map(|id| s.has_keyword(id, &KeywordAbility::Indestructible)), [true, false], "seat {me}");
    }
}
