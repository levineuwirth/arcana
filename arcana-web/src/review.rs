// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Looking back at a saved game: every choice its player made, scored.
//!
//! The game is stepped again from its seed and, at each of the player's
//! choices, the bot scores what could have been done ([`arcana_ai::review`]
//! says how, and when a move is marked). That needs the engine to play the
//! game as it was played, so a review is made as soon as a game is saved, by
//! the build that played it, on a thread of its own ([`Reviewer`]); a game
//! this build no longer replays is said to be so, and is not scored.
//!
//! The other seat's choices are scored the same way, from its side of the
//! table, and only when that is asked for ([`Reviewer::request`]).
//!
//! A review is kept beside its game, as `<id>.review.gz`, and the other
//! seat's as `<id>.review-opponent.gz`: one line of JSON each.

use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

use arcana_ai::plays::top_candidates;
use arcana_ai::review::{self as rules, taps_attackers};
use arcana_ai::search::PimcPolicy;
use arcana_core::actions::Action;
use arcana_core::engine::{new_game_first_player, step, try_step, EngineYield};
use arcana_core::record::Catchup;
use arcana_core::legal_actions::is_mana_activation;
use arcana_core::registry::CardRegistry;
use arcana_core::render::describe_action;
use arcana_core::state::{GameResult, GameState};
use arcana_core::types::{CardId, PlayerId};
use serde::{Deserialize, Serialize};

use crate::savedgame::{kind, GameStore, Kind, SavedGame, Summary};
pub use crate::savedgame::Whose;

/// The layout this build writes.
pub const FORMAT: u32 = 1;

/// The two checks' own streams, apart from the game's and the bot's.
const FIRST_STREAM: u64 = 0x7EAC_4E50_C0DE_0001;
const LONGER_STREAM: u64 = 0x7EAC_4E50_C0DE_0002;
/// And the other seat's review apart from the player's.
const OPPONENT_STREAM: u64 = 0x0BB0_5EA7_0000_0000;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Review {
    pub format: u32,
    /// The commit of the build that made it.
    pub commit: String,
    /// Why the game could not be scored; the rest is then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot: Option<String>,
    /// Whose choices these are.
    pub seat: PlayerId,
    /// The two checks, as worlds sampled and steps played out.
    pub first: (u32, u32),
    pub longer: (u32, u32),
    /// [`arcana_ai::review::WIN_SLOPE`]: a score `v` is a win chance of
    /// `1 / (1 + exp(-slope * v))`.
    pub slope: f32,
    /// How far behind a move is marked, and marked big, as a share of the
    /// chance of winning: 0.1 is ten points.
    pub floor: f32,
    pub big: f32,
    /// Choices the first check put that far behind and the longer one did not.
    pub cleared: usize,
    /// Choices that could not be scored: the bot's playout broke on them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failed: usize,
    pub points: Vec<Point>,
}

fn is_zero(n: &usize) -> bool { *n == 0 }

/// One choice, and what the checks made of it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Point {
    /// The choice's first move, an index into [`SavedGame::moves`], and how
    /// many moves it took: a spell paid for by two taps is three.
    pub mv: usize,
    pub len: usize,
    /// What was scored, in the order it was scored, and how many moves there
    /// were to score: more than were, where the bot takes a sample. One
    /// option is no choice (the rest were taps for mana with nothing to
    /// spend it on); it is kept for the chance of winning there.
    pub options: Vec<Scored>,
    pub of: usize,
    /// Which of them the game took, and which the first check liked best.
    pub made: usize,
    pub best: usize,
    /// "mistake" or "big", when both checks put the move made behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    /// The scores here are not to be compared, and nothing is marked on them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub doubt: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Scored {
    pub text: String,
    /// The score at the first check, for the player, in [-1, 1].
    pub first: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longer: Option<f32>,
}

/// The two checks' budgets. A test build runs unoptimized and takes smaller
/// ones; everything else takes the default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Checks {
    pub first: (u32, u32),
    pub longer: (u32, u32),
}

impl Default for Checks {
    fn default() -> Self { Checks { first: rules::FIRST, longer: rules::LONGER } }
}

impl Review {
    fn blank(seat: PlayerId, checks: Checks) -> Self {
        Review {
            format: FORMAT, commit: env!("ARCANA_COMMIT").to_string(), cannot: None, seat,
            first: checks.first, longer: checks.longer, slope: rules::WIN_SLOPE,
            floor: rules::FLOOR, big: rules::BIG, cleared: 0, failed: 0, points: Vec::new(),
        }
    }

    /// The review of a game that cannot be scored.
    pub fn cannot(why: String) -> Self {
        Review { cannot: Some(why), ..Self::blank(0, Checks::default()) }
    }
}

/// The decks of a saved game as this build's cards.
pub fn deck_ids(game: &SavedGame, reg: &CardRegistry) -> Result<Vec<Vec<CardId>>, String> {
    game.decks.iter().map(|d| d.iter().map(|n| reg.card_id_by_name(n)
        .ok_or_else(|| format!("this version has no card named {n}"))).collect()).collect()
}

/// Step the first `upto` moves of a saved game on this build and return where
/// they lead, or say that the game no longer goes as it was saved: at every
/// move the same player must be choosing, among as many choices, a move of
/// the same kind; and a whole game must end as it did.
///
/// The engine panics on a move it does not offer, so call this where a panic
/// is contained.
pub fn replays(
    summary: &Summary, game: &SavedGame, reg: &CardRegistry, upto: usize,
) -> Result<(GameState, EngineYield), String> {
    const CHANGED: &str = "the rules engine has changed since it was played, and it no longer goes the same way";
    if let Some(why) = &summary.incomplete {
        return Err(format!("it was not saved whole ({why})"));
    }
    if game.moves.len() != game.actions.len() || upto > game.actions.len() {
        return Err("its file is damaged".into());
    }
    let decks = deck_ids(game, reg)?;
    let (mut state, mut yld) = new_game_first_player(decks, reg, game.seed, summary.first);
    let mut catchup = Catchup::new(game.asks_order);
    for (a, m) in game.actions.iter().zip(&game.moves).take(upto) {
        while let Some(first) = catchup.missing(&state) { (state, yld) = step(state, first, reg); }
        let EngineYield::PendingDecision { player, legal_actions, .. } = &yld else {
            return Err(CHANGED.into());
        };
        let choices = legal_actions.iter().filter(|l| !matches!(l, Action::Concede)).count();
        if *player != m.by || choices != m.legal || kind(a, &state, reg) != m.kind {
            return Err(CHANGED.into());
        }
        (state, yld) = try_step(&state, catchup.renumber(a), reg).map_err(|_| CHANGED)?;
    }
    if upto == game.actions.len() {
        let winner = match &yld {
            EngineYield::GameOver(GameResult::Win(p)) => Some(Some(*p)),
            EngineYield::GameOver(_) => Some(None),
            EngineYield::PendingDecision { .. } => None,
        };
        if winner != Some(summary.winner) { return Err(CHANGED.into()); }
    }
    Ok((state, yld))
}

/// A choice in words: a play is called by what its taps pay for.
fn words(plan: &[Action], state: &GameState, reg: &CardRegistry) -> String {
    let (last, taps) = plan.split_last().expect("a choice is at least one action");
    let pays = !taps.is_empty() && taps.iter().all(|a| is_mana_activation(state, a, reg))
        && matches!(last, Action::CastSpell { .. } | Action::ActivateAbility { .. });
    if taps.is_empty() || pays { return describe_action(last, state, reg); }
    plan.iter().map(|a| describe_action(a, state, reg)).collect::<Vec<_>>().join(", then ")
}

/// The seat a review scores: the game's human, or the seat across from them.
pub fn seat_of(summary: &Summary, whose: Whose) -> Result<PlayerId, String> {
    let human = summary.seats.iter().position(|s| s.human).ok_or("nobody played it")?;
    match whose {
        Whose::Player => Ok(human as PlayerId),
        Whose::Opponent if summary.seats.len() == 2 => Ok(1 - human as PlayerId),
        Whose::Opponent => Err("it was not a game of two".into()),
    }
}

/// Score every choice the game's human made, or every one made across the
/// table. `progress` is told how many of the game's moves have been stepped.
/// An error is why the game cannot be scored at all.
pub fn score(
    summary: &Summary, game: &SavedGame, reg: &CardRegistry, checks: Checks, whose: Whose,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Review, String> {
    let seat = seat_of(summary, whose)?;
    replays(summary, game, reg, game.actions.len())?;
    let decks = deck_ids(game, reg)?;
    let apart = if whose == Whose::Opponent { OPPONENT_STREAM } else { 0 };
    let mut first = PimcPolicy::with_budget(
        game.seed ^ FIRST_STREAM ^ apart, decks.clone(), checks.first.0, checks.first.1, rules::CANDIDATES);
    let mut longer = PimcPolicy::with_budget(
        game.seed ^ LONGER_STREAM ^ apart, decks.clone(), checks.longer.0, checks.longer.1, rules::CANDIDATES);
    let mut review = Review::blank(seat, checks);
    let (mut state, mut yld) = new_game_first_player(decks, reg, game.seed, summary.first);
    let total = game.actions.len();
    let mut busy = 0;
    let mut catchup = Catchup::new(game.asks_order);
    for n in 0..total {
        while let Some(first) = catchup.missing(&state) { (state, yld) = step(state, first, reg); }
        let a = &catchup.renumber(&game.actions[n]);
        let EngineYield::PendingDecision { player, legal_actions, .. } = &yld else { unreachable!("it replays") };
        if n >= busy && *player == seat && game.moves[n].legal > 1 && !matches!(a, Action::Concede) {
            // The choice is this move and, after a tap for mana, the same
            // player's next ones up to what the mana was for.
            let mut end = n;
            while game.moves[end].kind == Kind::Mana && end + 1 < total
                && game.moves[end + 1].by == seat && !matches!(game.actions[end + 1], Action::Concede) {
                end += 1;
            }
            busy = end + 1;
            let made: Vec<Action> = game.actions[n..=end].iter().map(|a| catchup.renumber(a)).collect();
            let scored = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                point(&mut first, &mut longer, &state, reg, seat, legal_actions, &made, n)
            }));
            match scored {
                Ok(Some((p, cleared))) => { review.cleared += cleared as usize; review.points.push(p); }
                Ok(None) => {}
                Err(_) => review.failed += 1,
            }
        }
        (state, yld) = step(state, a.clone(), reg);
        progress(n + 1, total);
    }
    Ok(review)
}

/// One choice's point, and whether the longer check cleared it.
#[allow(clippy::too_many_arguments)]
fn point(
    first: &mut PimcPolicy, longer: &mut PimcPolicy, state: &GameState, reg: &CardRegistry,
    seat: PlayerId, legal: &[Action], made: &[Action], mv: usize,
) -> Option<(Point, bool)> {
    // Conceding is always offered and never a choice worth scoring.
    let legal: Vec<Action> = legal.iter().filter(|a| !matches!(a, Action::Concede)).cloned().collect();
    let legal = legal.as_slice();
    let (scored, at) = first.score_actions_and(state, reg, seat, legal, made);
    let (at, added) = at?;
    let best = (0..scored.len()).reduce(|b, i| if scored[i].score > scored[b].score { i } else { b })?;
    // A tap that no scored play begins with is scored as it stands, against
    // plays that are scored whole: not a fair comparison.
    let loose_tap = added && is_mana_activation(state, &made[0], reg);
    let doubt = taps_attackers(state, seat, legal, reg) || loose_tap;
    let mut options: Vec<Scored> = scored.iter()
        .map(|s| Scored { text: words(&s.plan, state, reg), first: round(s.score), longer: None })
        .collect();
    let gap = rules::behind(scored[best].score, scored[at].score);
    let (mut mark, mut cleared) = (None, false);
    if gap >= rules::FLOOR && !doubt {
        let (again, at2) = longer.score_actions_and(state, reg, seat, legal, made);
        let same = at2 == Some((at, added)) && again.len() == scored.len()
            && again.iter().zip(&scored).all(|(a, b)| a.plan == b.plan);
        if same {
            for (o, s) in options.iter_mut().zip(&again) { o.longer = Some(round(s.score)); }
            mark = rules::mark(gap, rules::behind(again[best].score, again[at].score));
            cleared = mark.is_none();
        }
    }
    let of = top_candidates(state, reg, seat, legal).len().max(options.len());
    Some((Point { mv, len: made.len(), options, of, made: at, best, mark: mark.map(|m| m.word().to_string()), doubt }, cleared))
}

fn round(v: f32) -> f32 { (v * 1000.0).round() / 1000.0 }

/// Where a game's review stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// The review, as JSON.
    Ready(String),
    /// Not made, and not asked for: the other seat's, until it is.
    Unasked,
    Queued,
    /// How many of the game's moves have been stepped.
    Scoring { done: usize, of: usize },
}

/// The thread that scores saved games, one at a time, and what it is doing.
pub struct Reviewer {
    store: Arc<GameStore>,
    queue: Mutex<mpsc::Sender<Job>>,
    doing: Arc<Mutex<HashMap<Job, (usize, usize)>>>,
}

/// A game's id, and whose choices in it.
type Job = (String, Whose);

impl Reviewer {
    pub fn start(store: Arc<GameStore>, reg: &'static CardRegistry, checks: Checks) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let doing: Arc<Mutex<HashMap<Job, (usize, usize)>>> = Arc::default();
        let me = Arc::new(Reviewer { store: store.clone(), queue: Mutex::new(tx), doing: doing.clone() });
        std::thread::Builder::new().name("arcana-review".into()).spawn(move || {
            for job in rx {
                let (id, whose) = (&job.0, job.1);
                let made = store.open(id).map(|(summary, game)| {
                    let mut tell = |done, of| { doing.lock().unwrap().insert(job.clone(), (done, of)); };
                    let scored = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                        || score(&summary, &game, reg, checks, whose, &mut tell)));
                    match scored {
                        Ok(Ok(r)) => r,
                        Ok(Err(why)) => Review::cannot(why),
                        Err(_) => Review::cannot("the rules engine stopped while replaying it".into()),
                    }
                });
                let kept = made.and_then(|r| serde_json::to_string(&r).map_err(|e| e.to_string()))
                    .and_then(|text| store.save_review(id, whose, &text));
                if let Err(e) = kept { eprintln!("[arcana-web] review of {id}: {e}"); }
                doing.lock().unwrap().remove(&job);
            }
        }).expect("spawn the review thread");
        me
    }

    /// Score the player's choices in this game when its turn comes, unless
    /// it is already waiting.
    pub fn ask(&self, id: &str) { self.enqueue(id, Whose::Player) }

    fn enqueue(&self, id: &str, whose: Whose) {
        let job = (id.to_string(), whose);
        let mut doing = self.doing.lock().unwrap();
        if doing.contains_key(&job) { return; }
        doing.insert(job.clone(), (0, 0));
        let _ = self.queue.lock().unwrap().send(job);
    }

    /// A review that is being made or was kept. One an earlier build could
    /// not make is as good as none.
    fn found(&self, id: &str, whose: Whose) -> Result<Option<Look>, String> {
        if let Some(&(done, of)) = self.doing.lock().unwrap().get(&(id.to_string(), whose)) {
            return Ok(Some(if of == 0 { Look::Queued } else { Look::Scoring { done, of } }));
        }
        let Some(text) = self.store.review(id, whose)? else { return Ok(None) };
        let r: Review = serde_json::from_str(&text).map_err(|e| format!("the saved review is damaged: {e}"))?;
        if r.format > FORMAT { return Err("the review was made by a later version".into()); }
        let stale = r.cannot.is_some() && r.commit != env!("ARCANA_COMMIT");
        Ok((!stale).then_some(Look::Ready(text)))
    }

    /// A review of the game, or how far along it is. A game with no review
    /// of the player's choices is queued for one; the other seat's are
    /// scored only when asked for ([`Reviewer::request`]).
    pub fn look(&self, id: &str, whose: Whose) -> Result<Look, String> {
        if let Some(found) = self.found(id, whose)? { return Ok(found); }
        self.store.open(id)?;
        if whose == Whose::Opponent { return Ok(Look::Unasked); }
        self.enqueue(id, whose);
        Ok(Look::Queued)
    }

    /// Ask for a review of the game, whoever's, unless there is one.
    pub fn request(&self, id: &str, whose: Whose) -> Result<Look, String> {
        if let Some(found) = self.found(id, whose)? { return Ok(found); }
        let (summary, _) = self.store.open(id)?;
        seat_of(&summary, whose)?;
        self.enqueue(id, whose);
        Ok(Look::Queued)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GameCore;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    fn catalog() -> &'static CardRegistry {
        static REG: OnceLock<&'static CardRegistry> = OnceLock::new();
        REG.get_or_init(|| Box::leak(Box::new(arcana_cards::build_catalog())))
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    fn scratch(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("arcana-review-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Scratch(dir)
    }

    /// Small enough for an unoptimized build.
    const QUICK: Checks = Checks { first: (2, 30), longer: (3, 40) };

    /// A game against the easy bot, played by the first land, spell or
    /// attack there is, and saved in `store`.
    fn a_saved_game(store: &Arc<GameStore>, seed: u64) -> String {
        let deck = arcana_ai::deckeval::sample_deck(catalog(), crate::DECK_SEED);
        let cfg: crate::MatchConfig = serde_json::from_value(serde_json::json!({
            "seats": [
                { "kind": "Local", "profile": { "name": "Robin" }, "deck": deck },
                { "kind": "Bot", "profile": { "name": "The Cleric" }, "deck": deck, "difficulty": "Easy" },
            ],
            "first_player": { "kind": "Seat", "index": 0 }, "seed": seed,
        })).unwrap();
        let mut core = GameCore::from_match_config(catalog(), &cfg).unwrap();
        core.keep_in(store.clone());
        let mut st = core.snapshot();
        for _ in 0..3000 {
            if st.view.game_over.is_some() {
                let Some(crate::SaveNote::Id(id)) = st.saved else { panic!("not saved: {:?}", st.saved) };
                return id;
            }
            let legal = &st.view.legal;
            let pick = |start: &str| legal.iter().find(|a| a.label.starts_with(start) && a.label != "Attack with nothing");
            // A spell is cast as the page casts it: its lands tapped, then it.
            let spell = st.view.players[0].hand.iter().find(|c| c.playable && !c.is_land).map(|c| c.id)
                .filter(|_| pick("Play ").is_none() && pick("Keep").is_none());
            if let Some(asked) = spell.and_then(|id| core.auto_tap_and_cast(id).ok()) {
                st = match asked.ways.first() {
                    Some(way) => core.apply_plan(&way.plan).expect("an offered way applies"),
                    None => asked,
                };
                continue;
            }
            let a = ["Keep", "Play ", "Attack with", "Cast "].iter().find_map(|s| pick(s))
                .or_else(|| pick("Pass"))
                .or_else(|| legal.iter().find(|a| a.label != "Concede"))
                .expect("something to do").index;
            st = core.apply_index(a).expect("a listed action applies");
        }
        panic!("the game did not end");
    }

    /// Every choice the player made is scored once, with the move made among
    /// what was scored, and a play of taps and a cast is one choice.
    #[test]
    fn a_saved_game_is_scored_choice_by_choice() {
        let dir = scratch("scored");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let id = a_saved_game(&store, 11);
        let (summary, game) = store.open(&id).unwrap();
        let mut told = Vec::new();
        let r = score(&summary, &game, catalog(), QUICK, Whose::Player, &mut |done, of| told.push((done, of))).unwrap();
        assert_eq!(told.last(), Some(&(game.actions.len(), game.actions.len())));
        assert_eq!((r.seat, r.cannot.as_deref(), r.failed), (0, None, 0));
        assert!(r.points.len() > 20, "only {} choices scored", r.points.len());

        let mut next = 0;
        let mut plays = 0;
        for p in &r.points {
            assert!(p.mv >= next, "move {} is in two choices", p.mv);
            next = p.mv + p.len;
            let last = &game.moves[next - 1];
            assert!(game.moves[p.mv..next].iter().all(|m| m.by == 0), "another player's move in a choice");
            assert!(game.moves[p.mv].legal > 1, "a forced move was scored");
            assert!(game.moves[p.mv..next - 1].iter().all(|m| m.kind == Kind::Mana), "a choice ran on past its play");
            assert!(p.made < p.options.len() && p.best < p.options.len() && p.of >= p.options.len());
            assert!(p.options.iter().all(|o| o.text != "Concede"), "conceding was scored");
            assert!(p.options.iter().all(|o| (-1.0..=1.0).contains(&o.first)));
            assert!(p.options[p.best].first >= p.options[p.made].first);
            if p.len > 1 && last.kind == Kind::Cast {
                plays += 1;
                assert_eq!(p.options[p.made].text, last.text, "a play is called by its cast");
            }
            // A mark needs the longer check, on every option.
            if p.mark.is_some() {
                assert!(!p.doubt && p.options.iter().all(|o| o.longer.is_some()));
                let gap = |f: fn(&Scored) -> f32| rules::behind(f(&p.options[p.best]), f(&p.options[p.made]));
                assert!(gap(|o| o.first) >= rules::FLOOR - 0.002 && gap(|o| o.longer.unwrap()) >= rules::FLOOR - 0.002);
            }
        }
        assert!(plays > 0, "no spell was paid for by taps: the game does not test plays");
        // Every choice that was the player's to make is in one of them.
        let covered = |n: usize| r.points.iter().any(|p| (p.mv..p.mv + p.len).contains(&n));
        for (n, m) in game.moves.iter().enumerate() {
            if m.by == 0 && m.legal > 1 && m.kind != Kind::Concede { assert!(covered(n), "move {n} ({}) was not scored", m.text); }
        }
        // The same game scores the same way again.
        assert_eq!(score(&summary, &game, catalog(), QUICK, Whose::Player, &mut |_, _| {}).unwrap(), r);
    }

    /// A saved game is taken up again before one of its moves, as it stood,
    /// and played on; a game this build plays another way is not.
    #[test]
    fn a_saved_game_is_played_on_from_one_of_its_moves() {
        let dir = scratch("on");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let id = a_saved_game(&store, 14);
        let (summary, game) = store.open(&id).unwrap();
        // The player's last attack: well into the game.
        let upto = game.moves.iter().rposition(|m| m.by == 0 && m.kind == Kind::Attack).expect("an attack");
        let mut core = GameCore::play_on(catalog(), &summary, &game, upto, 99).unwrap();
        let st = core.snapshot();
        let was = &game.positions[game.moves[upto].at];
        assert_eq!((st.view.turn, st.view.players[0].life, st.view.players[1].life),
                   (was.turn, was.seats[0].life, was.seats[1].life));
        assert!(st.view.game_over.is_none());
        let made = st.view.legal.iter().find(|a| a.label == game.moves[upto].text)
            .unwrap_or_else(|| panic!("{:?} is not on offer: {:?}", game.moves[upto].text, st.view.legal)).index;
        // It is a game like any other from here, and a new one: not saved
        // over the old.
        let next = core.apply_index(made).expect("the move applies");
        assert!(next.saved.is_none());
        assert_eq!(store.list().unwrap().0.len(), 1);

        // From the first move too.
        assert!(GameCore::play_on(catalog(), &summary, &game, 0, 99).is_ok());
        // Not past a move this build makes differently, and up to it still.
        let mut other = game.clone();
        let n = other.moves[..upto].iter().position(|m| m.legal > 1).unwrap();
        other.moves[n].legal += 1;
        let why = GameCore::play_on(catalog(), &summary, &other, upto, 99).err().expect("refused");
        assert!(why.contains("can't be played on") && why.contains("no longer goes the same way"), "{why}");
        assert!(GameCore::play_on(catalog(), &summary, &other, n, 99).is_ok());
        // Only a game against the bot.
        let mut two = summary.clone();
        two.seats[1].human = true;
        assert!(GameCore::play_on(catalog(), &two, &game, upto, 99).is_err());
    }

    /// A game saved before the engine asked for the order of triggered
    /// abilities (CR 603.3b) goes as it did, and is scored and played on by
    /// the moves it has. One that says it was asked, and lacks the answers,
    /// is refused.
    #[test]
    fn a_game_saved_before_triggers_were_ordered_still_opens() {
        use arcana_ai::search::{RandomStatePolicy, StatePolicy};
        use arcana_ai::session::{Seat, Session, Turn};
        use arcana_core::actions::{ChoiceKind, ChoiceResponse};
        let reg = catalog();
        // The Temples scry, which is a choice too: its number moves with each
        // answer the old file lacks.
        let deck: Vec<CardId> = [("Plains", 12), ("Temple of Enlightenment", 12), ("Soul Warden", 18), ("Soul's Attendant", 18)].iter()
            .flat_map(|(name, n)| vec![reg.card_id_by_name(name).unwrap(); *n]).collect();
        let mut s = Session::new(vec![deck.clone(), deck], reg, vec![Seat::Human, Seat::Human], 4);
        let mut random = RandomStatePolicy::new(4);
        while let Turn::AwaitingHuman { player, legal, .. } = s.advance() {
            // The first option was the engine's own order.
            let order = matches!(s.state().pending_choice.as_ref().map(|c| &c.kind), Some(ChoiceKind::NextTrigger { .. }));
            let a = if s.record().len() > 500 { Action::Concede } else if order { legal[0].clone() }
                else { random.choose(s.state(), reg, player, &legal) };
            s.apply(a);
        }
        let seats = [true, false].map(|human| crate::savedgame::SavedSeat {
            name: String::new(), human, difficulty: None, deck: String::new(), colors: Vec::new(), life: 0 });
        let (summary, new) = crate::savedgame::capture(s.record(), reg, 0, seats.to_vec());
        assert!(replays(&summary, &new, reg, new.actions.len()).is_ok());

        let (mut old, mut gone, mut later) = (new.clone(), 0, 0);
        (old.actions, old.moves) = (Vec::new(), Vec::new());
        for (a, m) in new.actions.iter().zip(&new.moves) {
            let mut a = a.clone();
            if let Action::SubmitResolutionChoice { id, response } = &mut a {
                if matches!(response, ChoiceResponse::NextTrigger { .. }) { gone += 1; continue; }
                *id -= gone;
                later += usize::from(gone > 0);
            }
            old.actions.push(a);
            old.moves.push(m.clone());
        }
        assert!(gone > 3 && later > 0, "only {gone} orders were asked for, and {later} choices after them");
        let mut json = serde_json::to_value(&old).unwrap();
        json.as_object_mut().unwrap().remove("asks_order").expect("a new file says it asks");
        let old: SavedGame = serde_json::from_value(json).unwrap();
        let all = old.actions.len();
        assert!(replays(&summary, &old, reg, all).is_ok());

        let r = score(&summary, &old, reg, QUICK, Whose::Player, &mut |_, _| {}).unwrap();
        assert!(!r.points.is_empty() && r.failed == 0, "{} scored, {} failed", r.points.len(), r.failed);
        assert!(r.points.iter().all(|p| old.moves[p.mv].by == 0 && old.moves[p.mv].legal > 1));
        for upto in [all / 3, all - 1] {
            let mut core = GameCore::play_on(reg, &summary, &old, upto, 99).unwrap();
            let made = &core.session.record().actions;
            assert!(made.len() > upto && made[..] == new.actions[..made.len()], "{} moves made of the first {upto}", made.len());
            assert_eq!(core.session.state().turn.turn_number, old.positions[old.moves[upto].at].turn);
            core.snapshot();
        }

        let claims = SavedGame { asks_order: true, ..old };
        assert!(replays(&summary, &claims, reg, all).is_err());
    }

    /// A game whose moves no longer fit the engine is refused, not scored.
    #[test]
    fn a_game_that_no_longer_replays_is_not_scored() {
        let dir = scratch("stale");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let id = a_saved_game(&store, 12);
        let (summary, game) = store.open(&id).unwrap();
        assert!(replays(&summary, &game, catalog(), game.actions.len()).is_ok());

        // One more choice than there was.
        let mut other = game.clone();
        let n = other.moves.iter().position(|m| m.legal > 1).unwrap();
        other.moves[n].legal += 1;
        let why = score(&summary, &other, catalog(), QUICK, Whose::Player, &mut |_, _| {}).unwrap_err();
        assert!(why.contains("no longer goes the same way"), "{why}");
        // Up to that move it still does.
        assert!(replays(&summary, &other, catalog(), n).is_ok());

        // A different ending.
        let mut lost = summary.clone();
        lost.winner = summary.winner.map(|w| 1 - w);
        assert!(replays(&lost, &game, catalog(), game.actions.len()).is_err());
        // A card this build does not have.
        let mut gone = game.clone();
        gone.decks[0][0] = "No Such Card".into();
        assert!(score(&summary, &gone, catalog(), QUICK, Whose::Player, &mut |_, _| {}).unwrap_err().contains("No Such Card"));
    }

    /// Look until the review is there.
    fn wait(reviewer: &Reviewer, id: &str, whose: Whose) -> (String, Review) {
        for _ in 0..3000 {
            match reviewer.look(id, whose).unwrap() {
                Look::Ready(text) => { let r = serde_json::from_str(&text).unwrap(); return (text, r); }
                Look::Queued | Look::Scoring { .. } => std::thread::sleep(std::time::Duration::from_millis(100)),
                Look::Unasked => panic!("nobody asked for it"),
            }
        }
        panic!("the review was never ready");
    }

    /// Looked at, a game's review is made on the review thread and kept
    /// beside the game; deleting the game removes it.
    #[test]
    fn a_review_is_made_once_and_kept_beside_its_game() {
        let dir = scratch("kept");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let id = a_saved_game(&store, 13);
        let reviewer = Reviewer::start(store.clone(), catalog(), QUICK);
        assert_eq!(store.review(&id, Whose::Player).unwrap(), None);
        let seen = reviewer.look(&id, Whose::Player).unwrap();
        assert!(matches!(seen, Look::Queued | Look::Scoring { .. }), "{seen:?}");
        let (text, r) = wait(&reviewer, &id, Whose::Player);
        assert!(r.cannot.is_none() && !r.points.is_empty());
        assert_eq!(store.review(&id, Whose::Player).unwrap().as_deref(), Some(text.as_str()));
        // The list still holds one game, and the review is no game.
        assert_eq!(store.list().unwrap().0.len(), 1);
        assert_eq!(store.list().unwrap().1, 0);
        store.delete(&id).unwrap();
        assert!(std::fs::read_dir(&dir.0).unwrap().next().is_none(), "the review outlived its game");
        assert!(reviewer.look(&id, Whose::Player).is_err());
    }

    /// The other seat's choices are scored when that is asked for and not
    /// before, from that seat, and kept apart from the player's review.
    #[test]
    fn the_other_seat_is_reviewed_only_when_asked_for() {
        let dir = scratch("theirs");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let id = a_saved_game(&store, 15);
        let (_, game) = store.open(&id).unwrap();
        let reviewer = Reviewer::start(store.clone(), catalog(), QUICK);
        let (mine, _) = wait(&reviewer, &id, Whose::Player);
        // Looking does not ask, however often.
        for _ in 0..2 { assert_eq!(reviewer.look(&id, Whose::Opponent).unwrap(), Look::Unasked); }
        assert_eq!(store.review(&id, Whose::Opponent).unwrap(), None);

        let asked = reviewer.request(&id, Whose::Opponent).unwrap();
        assert!(matches!(asked, Look::Queued | Look::Scoring { .. }), "{asked:?}");
        let (text, r) = wait(&reviewer, &id, Whose::Opponent);
        assert_eq!((r.seat, r.cannot.as_deref(), r.failed), (1, None, 0));
        assert!(r.points.len() > 10, "only {} of their choices scored", r.points.len());
        for p in &r.points {
            assert!(game.moves[p.mv..p.mv + p.len].iter().all(|m| m.by == 1), "move {} is not theirs", p.mv);
            assert!(game.moves[p.mv].legal > 1 && p.made < p.options.len());
        }
        for (n, m) in game.moves.iter().enumerate() {
            let covered = r.points.iter().any(|p| (p.mv..p.mv + p.len).contains(&n));
            if m.by == 1 && m.legal > 1 && m.kind != Kind::Concede { assert!(covered, "their move {n} ({}) was not scored", m.text); }
        }
        // Asked again, it is the one there is; and the player's is as it was.
        assert_eq!(reviewer.request(&id, Whose::Opponent).unwrap(), Look::Ready(text.clone()));
        assert_eq!(store.review(&id, Whose::Opponent).unwrap().as_deref(), Some(text.as_str()));
        assert_eq!(store.review(&id, Whose::Player).unwrap().as_deref(), Some(mine.as_str()));
        assert_eq!((store.list().unwrap().0.len(), store.list().unwrap().1), (1, 0));
        // Both go with the game, and a game that is gone is not asked about.
        store.delete(&id).unwrap();
        assert!(std::fs::read_dir(&dir.0).unwrap().next().is_none(), "a review outlived its game");
        assert!(reviewer.request(&id, Whose::Opponent).is_err());
    }
}
