// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Deterministic game record + replay.
//!
//! The engine is deterministic: a full game is captured by `(decks, seed,
//! actions)`. A [`GameRecord`] is therefore a tiny, fully-serializable game
//! transcript ([`Action`] and [`GameResult`] both derive serde) — and
//! [`replay_to`] reconstructs any intermediate [`GameState`] by re-running it,
//! WITHOUT serializing the live state (which can't yet, due to fn-pointer-
//! bearing continuous/replacement/triggered effects — see the TODO in
//! `state.rs`). This is the observability/repro backbone for self-play
//! analysis, human play, and multiplayer.

use serde::{Deserialize, Serialize};

use crate::actions::{Action, ChoiceKind, ChoiceResponse};
use crate::engine::{new_game, step, EngineYield};
use crate::registry::CardRegistry;
use crate::state::{GameResult, GameState};
use crate::types::CardId;

/// A complete, replayable game transcript.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameRecord {
    /// Per-player starting decks (the `new_game` argument).
    pub decks: Vec<Vec<CardId>>,
    /// RNG seed passed to `new_game` (drives shuffles).
    pub seed: u64,
    /// The action taken at each successive decision, in order.
    pub actions: Vec<Action>,
    /// Were the players asked to order their triggered abilities (CR 603.3b)?
    /// Not in a recording from before the engine asked, which has no answer
    /// to that question: see [`Catchup`].
    #[serde(default)]
    pub asks_order: bool,
    /// The terminal result, once the recorded game ended (`None` if the record
    /// is partial / still in progress).
    pub result: Option<GameResult>,
}

impl GameRecord {
    /// An empty record for a game about to be played/recorded.
    pub fn new(decks: Vec<Vec<CardId>>, seed: u64) -> Self {
        Self { decks, seed, actions: Vec::new(), asks_order: true, result: None }
    }

    /// Number of recorded decisions.
    pub fn len(&self) -> usize { self.actions.len() }
    pub fn is_empty(&self) -> bool { self.actions.is_empty() }
}

/// Makes a recording's moves again on this engine, which asks a player to
/// order their triggered abilities (CR 603.3b). An older recording has no
/// answer to that, because the engine put them on the stack in an order of
/// its own. That order is always the question's first option, so taking the
/// first keeps such a game as it was played.
pub struct Catchup {
    asks_order: bool,
    /// Answers given that the recording does not have. Each took a choice
    /// id, so the ids of the recording's own answers are behind by as many.
    added: u64,
}

impl Catchup {
    /// `asks_order` is the recording's ([`GameRecord::asks_order`]).
    pub fn new(asks_order: bool) -> Self { Self { asks_order, added: 0 } }

    /// The answer to give before the recording's next move, if it is one that
    /// the recording cannot have. Ask again once it is given.
    pub fn missing(&mut self, state: &GameState) -> Option<Action> {
        let open = state.pending_choice.as_ref().filter(|_| !self.asks_order)?;
        if !matches!(open.kind, ChoiceKind::NextTrigger { .. }) { return None; }
        self.added += 1;
        Some(Action::SubmitResolutionChoice { id: open.id, response: ChoiceResponse::NextTrigger { pick: 0 } })
    }

    /// The recording's move `a` as this engine takes it.
    pub fn renumber(&self, a: &Action) -> Action {
        let mut a = a.clone();
        if let Action::SubmitResolutionChoice { id, .. } = &mut a { *id += self.added; }
        a
    }
}

/// Re-run a record, applying its first `n` actions (clamped to the record
/// length), and return the resulting `(GameState, EngineYield)`. `n >=
/// actions.len()` replays the entire transcript. Stops early if the game ends
/// before `n` actions (extra actions in a well-formed record never do).
pub fn replay_to(
    record: &GameRecord,
    registry: &CardRegistry,
    n: usize,
) -> (GameState, EngineYield) {
    let (mut state, mut yld) = new_game(record.decks.clone(), registry, record.seed);
    let mut catchup = Catchup::new(record.asks_order);
    for action in record.actions.iter().take(n) {
        while let Some(first) = catchup.missing(&state) {
            (state, yld) = step(state, first, registry);
        }
        if matches!(yld, EngineYield::GameOver(_)) { break; }
        (state, yld) = step(state, catchup.renumber(action), registry);
    }
    (state, yld)
}

/// Replay the whole record to its final `(GameState, EngineYield)`.
pub fn replay(record: &GameRecord, registry: &CardRegistry) -> (GameState, EngineYield) {
    replay_to(record, registry, record.actions.len())
}

// Integration tests (which need the card catalog via arcana-cards) live in
// arcana-ai, where arcana-core is a normal dependency and the types unify —
// arcana-core's own dev-dep on arcana-cards would otherwise compile a second,
// non-unifying copy of arcana-core.
