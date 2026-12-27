// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! `arcana-web` contains a panic inside `engine::step` and goes on serving
//! the game. That is sound only if the session still holds the position
//! and the transcript from before the action that panicked. `Session::apply`
//! used to record the action first, swap a blank state into the session and
//! step the real one by value, so after the unwind the game was gone and the
//! panicking action was in the transcript a networked match is restored from.
//!
//! An action that is not legal is refused before the engine starts on it:
//! `Session::try_apply` says why, and `Session::apply` panics.
use std::panic::{catch_unwind, AssertUnwindSafe};

use arcana_ai::session::{Seat, Session, Turn};
use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, TypeLine};

/// Two seats with decks of free instants whose effect panics.
fn trapped(registry: &mut CardRegistry) -> Vec<Vec<CardId>> {
    fn trap(_: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> { panic!("the trap went off") }
    let name = registry.interner_mut().intern("Trap");
    let card = registry.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine(TypeLine::INSTANT),
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        ..Default::default()
    }).with_spell_ability(SpellAbilityDef {
        text: "Panic.".into(), target_requirements: Vec::new(), modal: None, effect: trap,
    }));
    vec![vec![card; 40]; 2]
}

#[test]
fn an_action_that_fails_leaves_the_session_on_the_position_before_it() {
    let mut r = CardRegistry::new();
    let decks = trapped(&mut r);
    let mut session = Session::new(decks, &r, vec![Seat::Human, Seat::Human], 7);
    // The caster passes on their own spell by themselves (auto-pass).
    let wanted: [fn(&Action) -> bool; 3] = [
        |a| matches!(a, Action::MulliganKeep), |a| matches!(a, Action::MulliganKeep),
        |a| matches!(a, Action::CastSpell { .. }),
    ];
    for wanted in wanted {
        let Turn::AwaitingHuman { legal, .. } = session.advance() else { panic!("a decision") };
        session.apply(legal.into_iter().find(wanted).expect("it is offered"));
    }

    let Turn::AwaitingHuman { player, legal, .. } = session.advance() else { panic!("a decision") };
    let objects = session.state().objects.iter().count();
    let recorded = session.record().actions.len();
    // No choice is pending, so this answers nothing.
    let off_list = Action::SubmitResolutionChoice { id: 0, response: ChoiceResponse::PayOrDecline { pay: true } };
    let unchanged = |session: &mut Session, what: &str| {
        assert_eq!(session.state().objects.iter().count(), objects, "{what}: the session still holds the game");
        assert_eq!(session.record().actions.len(), recorded, "{what}: the action is not in the transcript");
        let Turn::AwaitingHuman { player: again, legal: same, .. } = session.advance()
            else { panic!("{what}: the decision is still pending") };
        assert_eq!((again, &same), (player, &legal), "{what}: the same player faces the same choices");
    };
    let said = |outcome: std::thread::Result<()>| {
        let what = outcome.expect_err("it panics");
        what.downcast_ref::<String>().cloned().or_else(|| what.downcast_ref::<&str>().map(|s| s.to_string())).unwrap()
    };

    let why = session.try_apply(&off_list).expect_err("it is refused");
    assert_eq!(why.to_string(), "nothing asks for this now");
    unchanged(&mut session, "refused");
    let words = said(catch_unwind(AssertUnwindSafe(|| session.apply(off_list))));
    assert!(words.starts_with("illegal action: nothing asks for this now"), "{words}");
    unchanged(&mut session, "refused with a panic");
    // The other player's pass lets the trap resolve, and the engine panics part-way.
    let words = said(catch_unwind(AssertUnwindSafe(|| session.apply(Action::PassPriority))));
    assert_eq!(words, "the trap went off");
    unchanged(&mut session, "a panic in a card");

    // The game goes on from there.
    let cast = legal.iter().find(|a| matches!(a, Action::CastSpell { .. })).expect("another trap");
    session.apply(cast.clone());
    assert_eq!(session.record().actions.len(), recorded + 1, "an applied action is recorded once");
    assert_eq!(session.record().actions.last(), Some(cast));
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
            // Notable (not PassPriority) and not legal, so the session panics on it.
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
    assert!(outcome.is_err(), "the bot's illegal action panics");
    assert_eq!(session.record().actions.len(), recorded,
        "an unapplied bot action is not in the transcript");
    assert!(session.recent_actions().is_empty(),
        "an unapplied bot action is not in recent_actions");
}
