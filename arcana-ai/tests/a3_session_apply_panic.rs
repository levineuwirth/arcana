// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! `arcana-web` contains a panic inside `engine::step` and goes on serving
//! the game. That is sound only if the session still holds the position
//! and the transcript from before the action that panicked. `Session::apply`
//! used to record the action first, swap a blank state into the session and
//! step the real one by value, so after the unwind the game was gone and the
//! panicking action was in the transcript a networked match is restored from.
use std::panic::{catch_unwind, AssertUnwindSafe};

use arcana_ai::session::{Seat, Session, Turn};
use arcana_core::actions::{Action, ChoiceResponse};

#[test]
fn a_panic_inside_step_leaves_the_session_on_the_position_before_it() {
    let r = arcana_cards::build_catalog();
    let deck = arcana_ai::deckeval::sample_deck(&r, 1);
    let mut session = Session::new(vec![deck.clone(), deck], &r, vec![Seat::Human, Seat::Human], 7);
    let Turn::AwaitingHuman { player, legal, .. } = session.advance()
        else { panic!("a new game opens on a decision") };
    let objects = session.state().objects.iter().count();
    let recorded = session.record().actions.len();
    assert!(objects > 0);

    // No resolution choice is pending, so this answer is off the legal list
    // and the engine panics on it by policy.
    let off_list = Action::SubmitResolutionChoice { id: 0, response: ChoiceResponse::PayOrDecline { pay: true } };
    assert!(!legal.contains(&off_list));
    let outcome = catch_unwind(AssertUnwindSafe(|| session.apply(off_list)));
    assert!(outcome.is_err(), "the off-list action panics inside step");

    assert_eq!(session.state().objects.iter().count(), objects,
        "the session still holds the game it had before the panic");
    assert_eq!(session.record().actions.len(), recorded,
        "an action that was not applied is not in the transcript");

    // The same decision is still pending, and the game goes on from it.
    let Turn::AwaitingHuman { player: again, legal: same, .. } = session.advance()
        else { panic!("the decision is still pending") };
    assert_eq!((again, &same), (player, &legal), "the same player faces the same choices");
    session.apply(legal[0].clone());
    assert_eq!(session.record().actions.len(), recorded + 1, "an applied action is recorded once");
    assert_eq!(session.record().actions.last(), Some(&legal[0]));
}

#[test]
fn a_panicking_bot_action_is_not_left_in_recent_actions() {
    struct BadBot;
    impl arcana_ai::search::StatePolicy for BadBot {
        fn choose(
            &mut self,
            _state: &arcana_core::state::GameState,
            _registry: &arcana_core::registry::CardRegistry,
            _decider: arcana_core::types::PlayerId,
            _legal: &[Action],
        ) -> Action {
            // Notable (not PassPriority) and off-list, so step panics on it.
            Action::SubmitResolutionChoice {
                id: 0,
                response: ChoiceResponse::PayOrDecline { pay: true },
            }
        }
    }

    let r = arcana_cards::build_catalog();
    let deck = arcana_ai::deckeval::sample_deck(&r, 1);
    let mut session = Session::new(
        vec![deck.clone(), deck],
        &r,
        vec![Seat::Bot(Box::new(BadBot)), Seat::Human],
        7,
    );
    let recorded = session.record().actions.len();
    let outcome = catch_unwind(AssertUnwindSafe(|| session.advance()));
    assert!(outcome.is_err(), "the off-list bot action panics inside step");
    assert_eq!(session.record().actions.len(), recorded,
        "an unapplied bot action is not in the transcript");
    assert!(session.recent_actions().is_empty(),
        "an unapplied bot action is not in recent_actions");
}
