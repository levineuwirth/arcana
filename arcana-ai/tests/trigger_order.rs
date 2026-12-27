// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The order of a player's triggered abilities (CR 603.3b) in recorded games
//! and in a session. A game recorded before the engine asked for the order
//! has no answers to that question and still replays as it was played.

use arcana_ai::search::{RandomStatePolicy, StatePolicy};
use arcana_ai::session::{Seat, Session, Turn};
use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::record::{replay, replay_to, GameRecord};
use arcana_core::registry::CardRegistry;
use arcana_core::types::{CardId, PlayerId};

/// Creatures that watch creatures enter, in two kinds, and lands that scry,
/// which is a choice too.
fn deck(reg: &CardRegistry) -> Vec<CardId> {
    [("Plains", 14), ("Temple of Enlightenment", 8), ("Soul Warden", 12), ("Soul's Attendant", 12), ("Savannah Lions", 14)].iter()
        .flat_map(|(name, n)| vec![reg.card_id_by_name(name).unwrap(); *n]).collect()
}

fn session(reg: &CardRegistry, seed: u64) -> Session<'_> {
    Session::new(vec![deck(reg), deck(reg)], reg, vec![Seat::Human, Seat::Human], seed)
}

/// The pick and how many abilities wait, if `s` is asking for an order.
fn waiting(s: &Session) -> Option<(PlayerId, usize)> {
    let open = s.state().pending_choice.as_ref()?;
    let ChoiceKind::NextTrigger { options } = &open.kind else { return None };
    Some((open.choosing_player, options.iter().map(|o| o.at.len()).sum()))
}

fn is_order(a: &Action) -> bool {
    matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::NextTrigger { .. }, .. })
}

/// A game played at random but for the order of triggers, where the first
/// option is taken: the order before there was a question.
fn game(reg: &CardRegistry, seed: u64) -> GameRecord {
    let mut s = session(reg, seed);
    let mut random = RandomStatePolicy::new(seed);
    while let Turn::AwaitingHuman { player, legal, .. } = s.advance() {
        let a = if waiting(&s).is_some() { legal[0].clone() } else { random.choose(s.state(), reg, player, &legal) };
        s.apply(a);
        if s.record().len() > 3000 { break; }
    }
    s.record().clone()
}

/// `new` as an engine that never asked would have recorded it: without the
/// answers, and with the later choices numbered as if they had not been.
/// Says how many there were of those.
fn before_the_question(new: &GameRecord) -> (GameRecord, usize) {
    let mut old = new.clone();
    old.actions.clear();
    let (mut gone, mut later) = (0, 0);
    for a in &new.actions {
        if is_order(a) { gone += 1; continue; }
        let mut a = a.clone();
        if let Action::SubmitResolutionChoice { id, .. } = &mut a { *id -= gone; later += usize::from(gone > 0); }
        old.actions.push(a);
    }
    // Such a file does not have the field.
    let mut json = serde_json::to_value(&old).unwrap();
    json.as_object_mut().unwrap().remove("asks_order").expect("a new recording says it asks");
    let old: GameRecord = serde_json::from_value(json).unwrap();
    assert!(!old.asks_order);
    (old, later)
}

#[test]
fn an_older_recording_replays_as_it_was_played() {
    let reg = arcana_cards::build_catalog();
    let (mut answers, mut later) = (0, 0);
    for seed in [1, 2, 3] {
        let new = game(&reg, seed);
        answers += new.actions.iter().filter(|a| is_order(a)).count();
        let (old, n) = before_the_question(&new);
        later += n;

        let (as_new, as_old) = (replay(&new, &reg).0, replay(&old, &reg).0);
        assert_eq!(as_old.result, as_new.result, "seed {seed}");
        assert_eq!(as_old.event_log, as_new.event_log, "seed {seed}");

        // A session takes it up and gives the missing answers, so what it
        // goes on to record is a new recording.
        let mut s = session(&reg, seed);
        s.replay(&old.actions, old.asks_order);
        assert_eq!(s.record().actions, new.actions, "seed {seed}");
        assert!(s.record().asks_order);

        // Its moves are counted as they were: after the first half of them.
        let half = old.actions.len() / 2;
        let then = new.actions.iter().enumerate().filter(|(_, a)| !is_order(a)).nth(half - 1).unwrap().0 + 1;
        assert_eq!(replay_to(&old, &reg, half).0.event_log, replay_to(&new, &reg, then).0.event_log, "seed {seed}");
    }
    assert!(answers > 20 && later > 5, "{answers} orders and {later} choices after them: the games do not test this");
}

/// An order that names an ability past the last one waiting is refused, and
/// the game is as it was: the same question, which can still be answered.
#[test]
fn a_pick_past_the_end_is_refused_and_changes_nothing() {
    let reg = arcana_cards::build_catalog();
    let mut s = session(&reg, 1);
    let mut random = RandomStatePolicy::new(1);
    while waiting(&s).is_none() {
        let Turn::AwaitingHuman { player, legal, .. } = s.advance() else { panic!("no order was asked for") };
        if waiting(&s).is_none() { let a = random.choose(s.state(), &reg, player, &legal); s.apply(a); }
    }
    let open = s.state().pending_choice.clone().expect("it is asked");
    let ChoiceKind::NextTrigger { options } = &open.kind else { unreachable!() };
    let pick = |pick| Action::SubmitResolutionChoice { id: open.id, response: ChoiceResponse::NextTrigger { pick } };
    let now = |s: &Session| (format!("{:?}", s.state()), s.record().actions.clone(), format!("{:?}", s.pending()));
    let before = now(&s);
    for past in [options.len(), usize::MAX] {
        let why = s.try_apply(&pick(past)).expect_err("there is no such ability");
        assert_eq!(why.to_string(), "no such ability is waiting");
        assert!(now(&s) == before, "a refused pick changed the game");
    }
    let made = s.record().len();
    s.try_apply(&pick(options.len() - 1)).expect("the last one can be picked");
    assert_eq!(s.record().len(), made + 1);
    assert!(now(&s) != before);
}

/// "Any order" answers for the abilities that wait now, and not for those
/// that trigger later.
#[test]
fn a_player_can_leave_the_order_of_a_batch() {
    let reg = arcana_cards::build_catalog();
    let mut s = session(&reg, 1);
    let mut random = RandomStatePolicy::new(1);
    let (mut left, mut again, mut most) = (0, 0, 0);
    while let Turn::AwaitingHuman { player, legal, .. } = s.advance() {
        let Some((who, n)) = waiting(&s) else {
            let a = random.choose(s.state(), &reg, player, &legal);
            s.apply(a);
            continue;
        };
        assert_eq!(who, player);
        assert_eq!(s.may_leave_order(player), n > 2, "{n} waiting: with two, one pick settles both");
        assert!(!s.may_leave_order(1 - player));
        if n <= 2 { s.apply(legal[0].clone()); continue; }
        if left > 0 { again += 1; }
        let (batch, before) = (s.state().trigger_event_cursor, s.record().len());
        s.leave_order(player);
        s.advance();
        let given = &s.record().actions[before..];
        assert!(given.iter().any(is_order), "the engine's order is recorded as answers");
        most = most.max(given.iter().filter(|a| is_order(a)).count());
        assert!(waiting(&s).is_none() || s.state().trigger_event_cursor != batch, "nothing more is asked about this batch");
        left += 1;
    }
    assert!(left > 0 && again > 0, "left {left} orders, asked again {again} times");
    assert!(most > 1, "no batch had a second question to save");
}
