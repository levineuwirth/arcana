// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A recorded game replayed on this build's engine.
//!
//! `GameState` cannot be serialized, so a position is rebuilt by stepping the
//! game from its seed. An engine or card fix made since the recording can send
//! that replay elsewhere. [`Timeline::replay`] therefore checks every decision
//! against what the file says of it and keeps only the positions before the
//! first mismatch. The check is necessary, not sufficient: the file records
//! each labeled decision's player, turn and number of legal actions, and the
//! ending, but not the board.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use arcana_core::actions::Action;
use arcana_core::engine::{new_game, step, EngineYield};
use arcana_core::registry::CardRegistry;
use arcana_core::state::{GameResult, GameState};
use arcana_core::types::{CardId, PlayerId};

use super::corpus::{Ending, Game, Label, Moves};
use super::decisions::{self, Decision};

/// A state is kept every this many decisions; the rest are stepped to.
const KEEP_EVERY: usize = 32;

thread_local! {
    static CONTAINED: Cell<bool> = const { Cell::new(false) };
}

/// Keep panics contained by [`contain`] off the terminal. Call it after
/// anything else that installs a hook (`ratatui::init` does).
pub fn install_quiet_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !CONTAINED.with(Cell::get) {
            prev(info);
        }
    }));
}

/// Run engine code, turning a panic into its message. The engine panics on an
/// off-list action by policy, and a replay that has drifted can reach one.
fn contain<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    let before = CONTAINED.with(|c| c.replace(true));
    let r = catch_unwind(AssertUnwindSafe(f));
    CONTAINED.with(|c| c.set(before));
    r.map_err(|p| {
        let msg = p.downcast_ref::<String>().cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "no message".into());
        format!("the engine panicked: {msg}")
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Divergence {
    /// The first decision that does not match, or the number of moves when
    /// only the ending differs.
    pub decision: usize,
    pub why: String,
}

/// The state at a decision, with what could be done there.
pub struct Position {
    pub state: GameState,
    pub player: PlayerId,
    pub legal: Vec<Action>,
    /// The index of the move the game made.
    pub chosen: usize,
}

pub struct Timeline {
    kept: Vec<(GameState, EngineYield)>,
    /// Each replayed move's index in its legal list.
    chosen: Vec<usize>,
    /// The labeled decisions whose candidates this build lists as the file
    /// does.
    pub decisions: BTreeMap<usize, Decision>,
    pub divergence: Option<Divergence>,
}

impl Timeline {
    /// Replay `game`. `list` also works out its labels' candidates
    /// ([`Self::decisions`]), which takes far longer than the replay.
    pub fn replay(game: &Game, decks: Vec<Vec<CardId>>, reg: &CardRegistry, list: bool) -> Timeline {
        let mut t = Timeline { kept: Vec::new(), chosen: Vec::new(), decisions: BTreeMap::new(), divergence: None };
        let (mut listed, mut moves) = (BTreeMap::new(), Vec::new());
        if let Err(why) = t.run(game, decks, reg, list, &mut listed, &mut moves) {
            t.divergence = Some(Divergence { decision: t.chosen.len(), why });
            // The mismatch is seen at this decision but was caused by an
            // earlier step, so the state here is already wrong.
            t.kept.truncate(t.chosen.len().div_ceil(KEEP_EVERY));
        }
        t.decisions = decisions::resolve(listed, &moves);
        t
    }

    fn run(&mut self, game: &Game, decks: Vec<Vec<CardId>>, reg: &CardRegistry, list: bool,
           listed: &mut BTreeMap<usize, Vec<Vec<Action>>>, moves: &mut Vec<(PlayerId, Action)>) -> Result<(), String> {
        let (mut state, mut yld) = contain(|| new_game(decks, reg, game.engine_seed))?;
        let mut choices = 0u64;
        for n in 0..game.moves.len() {
            let i = check_decision(game, n, &state, &yld, &mut choices)?;
            if n % KEEP_EVERY == 0 {
                self.kept.push((state.clone(), yld.clone()));
            }
            let EngineYield::PendingDecision { player, mut legal_actions, .. } = yld else { unreachable!("checked") };
            if list {
                if let Some(c) = contain(|| decisions::candidates(game, n, &state, player, &legal_actions, reg))? {
                    listed.insert(n, c);
                }
            }
            self.chosen.push(i);
            let a = legal_actions.swap_remove(i);
            moves.push((player, a.clone()));
            (state, yld) = contain(|| step(state, a, reg))?;
        }
        check_ending(&game.ending, &yld)
    }

    /// Decisions whose positions can be shown.
    pub fn len(&self) -> usize { self.chosen.len() }

    /// Visit every position in order, stepping the game once.
    pub fn walk(&self, reg: &CardRegistry, mut f: impl FnMut(usize, &GameState, PlayerId, &[Action])) {
        let Some((mut state, mut yld)) = self.kept.first().cloned() else { return };
        for (n, &i) in self.chosen.iter().enumerate() {
            let EngineYield::PendingDecision { player, mut legal_actions, .. } = yld else { unreachable!("replayed") };
            f(n, &state, player, &legal_actions);
            if n + 1 == self.chosen.len() { return; }
            (state, yld) = step(state, legal_actions.swap_remove(i), reg);
        }
    }

    /// The candidate taken at decision `n`, whose label is `l`.
    pub fn made(&self, n: usize, l: &Label) -> Option<usize> {
        self.decisions.get(&n).map_or_else(|| l.made_in_file(), |d| d.made)
    }

    /// The position at decision `n`, which must be below [`Self::len`].
    pub fn at(&self, n: usize, reg: &CardRegistry) -> Position {
        let k = n / KEEP_EVERY;
        let (mut state, mut yld) = self.kept[k].clone();
        for m in k * KEEP_EVERY..n {
            let EngineYield::PendingDecision { mut legal_actions, .. } = yld else { unreachable!("replayed") };
            (state, yld) = step(state, legal_actions.swap_remove(self.chosen[m]), reg);
        }
        let EngineYield::PendingDecision { player, legal_actions, .. } = yld else { unreachable!("replayed") };
        Position { state, player, legal: legal_actions, chosen: self.chosen[n] }
    }
}

/// Check decision `n` against the file and return the move's index.
fn check_decision(game: &Game, n: usize, state: &GameState, yld: &EngineYield, choices: &mut u64) -> Result<usize, String> {
    let EngineYield::PendingDecision { player, legal_actions, .. } = yld else {
        return Err("the game is already over in replay".into());
    };
    let len = legal_actions.len();
    let label = game.labels.get(&n);
    if let Some(l) = label {
        let (want, got) = ((l.player, l.turn, l.legal_len), (*player, state.turn.turn_number, len));
        if want != got {
            return Err(format!(
                "recorded P{} on turn {} with {} legal actions; replayed P{} on turn {} with {}",
                want.0, want.1, want.2, got.0, got.1, got.2));
        }
    }
    if let Some(stride) = game.stride {
        let due = len > 1 && *choices % stride == 0;
        let handover = label.is_some_and(|l| l.phase == Some(2));
        if due != label.is_some() && !handover {
            return Err(format!("{len} legal actions in replay, where the file has {} label",
                if due { "no" } else { "a" }));
        }
        *choices += (len > 1) as u64;
    }
    let i = match &game.moves {
        Moves::Indices(v) => v[n],
        Moves::Actions(v) => legal_actions.iter().position(|a| *a == v[n])
            .ok_or("the recorded action is not legal in replay")?,
    };
    if i >= len {
        return Err(format!("move {i} of {len} legal actions"));
    }
    if label.is_some_and(|l| l.chosen != i) {
        return Err(format!("the label's move is not the game's move {i}"));
    }
    Ok(i)
}

fn check_ending(want: &Ending, got: &EngineYield) -> Result<(), String> {
    let ok = match (want, got) {
        (Ending::Win(p), EngineYield::GameOver(GameResult::Win(w))) => p == w,
        (Ending::Draw, EngineYield::GameOver(r)) => !matches!(r, GameResult::Win(_)),
        (Ending::Stuck, EngineYield::PendingDecision { legal_actions, .. }) => legal_actions.is_empty(),
        (Ending::Stopped(_), EngineYield::PendingDecision { legal_actions, .. }) => !legal_actions.is_empty(),
        (Ending::Open, _) => true,
        _ => false,
    };
    if ok {
        return Ok(());
    }
    let got = match got {
        EngineYield::GameOver(r) => format!("{r:?}"),
        EngineYield::PendingDecision { legal_actions, .. } => format!("a decision with {} legal actions", legal_actions.len()),
    };
    Err(format!("recorded ending {want:?}; replay ends in {got}"))
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeMap;

    use arcana_ai::search::{play_match_recorded, RandomStatePolicy, StatePolicy};

    use super::super::corpus::{Candidate, DeckSource, Label};
    use super::*;

    /// A random self-play game as a corpus would hold it: moves by index, and
    /// a label at every decision with a choice. The made move scores 0 and the
    /// first other action scores `n % 3 / 10`, so some labels are gaps.
    pub fn labeled_game(reg: &CardRegistry, seed: u64) -> Game {
        let decks = vec![arcana_ai::deckeval::sample_deck(reg, 5), arcana_ai::deckeval::sample_deck(reg, 7)];
        let (mut a, mut b) = (RandomStatePolicy::new(1), RandomStatePolicy::new(2));
        let mut seats: Vec<&mut dyn StatePolicy> = vec![&mut a, &mut b];
        let (_, rec) = play_match_recorded(decks.clone(), reg, seed, &mut seats, 4000);
        let (mut state, mut yld) = new_game(decks.clone(), reg, seed);
        let (mut labels, mut idx) = (BTreeMap::new(), Vec::new());
        for (n, act) in rec.actions.iter().enumerate() {
            let EngineYield::PendingDecision { player, legal_actions, .. } = yld else { panic!("over at {n}") };
            let chosen = legal_actions.iter().position(|x| x == act).unwrap();
            if legal_actions.len() > 1 {
                let other = (chosen + 1) % legal_actions.len();
                labels.insert(n, Label {
                    player, turn: state.turn.turn_number, legal_len: legal_actions.len(), chosen, value: Some(0.0),
                    candidates: vec![(Candidate::Action(chosen), 0.0), (Candidate::Action(other), (n % 3) as f32 / 10.0)],
                    second: None,
                    phase: None,
                });
            }
            idx.push(chosen);
            (state, yld) = step(state, act.clone(), reg);
        }
        let ending = match yld {
            EngineYield::GameOver(GameResult::Win(p)) => Ending::Win(p),
            EngineYield::GameOver(_) => Ending::Draw,
            _ => Ending::Stopped("cap".into()),
        };
        Game { key: "test".into(), settings: String::new(), decks: DeckSource::Inline(decks), engine_seed: seed,
            moves: Moves::Indices(idx), labels, stride: Some(1), ending, second: None }
    }

    fn replay(g: &Game, reg: &CardRegistry) -> Timeline {
        let DeckSource::Inline(d) = &g.decks else { unreachable!() };
        Timeline::replay(g, d.clone(), reg, true)
    }

    #[test]
    fn a_game_replays_and_every_position_is_the_one_played_through() {
        let reg = arcana_cards::build_catalog();
        let g = labeled_game(&reg, 5);
        let t = replay(&g, &reg);
        assert_eq!(t.divergence, None);
        assert_eq!(t.len(), g.moves.len());
        assert!(t.len() > 2 * KEEP_EVERY, "the game crosses kept states");
        // Walk it once straight through; `at` must agree everywhere.
        let DeckSource::Inline(d) = &g.decks else { unreachable!() };
        let Moves::Indices(acts) = &g.moves else { unreachable!() };
        let (mut state, mut yld) = new_game(d.clone(), &reg, g.engine_seed);
        let mut straight = Vec::new();
        for (n, &i) in acts.iter().enumerate() {
            let EngineYield::PendingDecision { player, legal_actions, .. } = yld else { panic!() };
            let p = t.at(n, &reg);
            assert_eq!((p.player, &p.legal, p.chosen), (player, &legal_actions, i), "decision {n}");
            assert_eq!(arcana_core::render::render(&p.state, &reg), arcana_core::render::render(&state, &reg));
            straight.push((player, arcana_core::render::render(&state, &reg)));
            (state, yld) = step(state, legal_actions[i].clone(), &reg);
        }
        let mut walked = Vec::new();
        t.walk(&reg, |n, s, p, _| {
            assert_eq!(n, walked.len());
            walked.push((p, arcana_core::render::render(s, &reg)));
        });
        assert_eq!(walked, straight);
    }

    #[test]
    fn each_kind_of_mismatch_is_a_divergence_at_its_decision() {
        let reg = arcana_cards::build_catalog();
        let good = labeled_game(&reg, 5);
        let at = *good.labels.keys().nth(40).unwrap();
        let diverged = |f: &dyn Fn(&mut Game)| {
            let mut g = good.clone();
            f(&mut g);
            let t = replay(&g, &reg);
            let d = t.divergence.clone().expect("diverges");
            assert_eq!(t.len(), d.decision);
            if t.len() > 0 { t.at(t.len() - 1, &reg); }
            d.decision
        };
        assert_eq!(diverged(&|g| g.labels.get_mut(&at).unwrap().turn += 1), at);
        assert_eq!(diverged(&|g| g.labels.get_mut(&at).unwrap().legal_len += 1), at);
        assert_eq!(diverged(&|g| { g.labels.remove(&at); }), at, "a choice the file does not label");
        assert_eq!(diverged(&|g| { let Moves::Indices(v) = &mut g.moves else { unreachable!() }; v[at] = 9999; }), at);
        assert_eq!(diverged(&|g| g.ending = Ending::Stuck), good.moves.len());
        assert!(diverged(&|g| g.engine_seed += 1) < good.moves.len());
    }

    #[test]
    fn an_engine_panic_is_contained_and_named() {
        assert_eq!(contain(|| -> u8 { panic!("off-list {}", 3) }), Err("the engine panicked: off-list 3".into()));
        assert_eq!(contain(|| 7), Ok(7));
    }
}
