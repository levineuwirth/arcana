// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Server-side match registry + lobby for networked 2-player duels.
//!
//! The solo vs-AI game lives in its own global [`GameCore`] (untouched by this
//! module); this registry holds the *networked* games keyed by a short join
//! code. A host creates a lobby (taking seat 0); a guest joins by code (seat 1),
//! at which point the two-human [`GameCore`] is built and the match goes
//! [`MatchStatus::Active`]. Every play call carries `(code, seat, token)` and is
//! authenticated before touching the game, so one client can't act as the other.
//!
//! CONCURRENCY: each Active match runs its [`GameCore`] on its OWN OS thread
//! (`run_match`), so heavy work in one game (e.g. a `suggest` rollout) never
//! blocks another match or the solo game. `Matches` is the Send+Sync coordinator
//! — it holds only per-match command SENDERS + lobby metadata, lives in the
//! axum `AppState` behind a `Mutex`, and authenticates/routes without touching
//! any game. Async handlers get a [`MatchSender`] (lock released first) and
//! await the per-match thread, so no lock is ever held across an await. This
//! sidesteps `GameCore: !Send`: the core is built from `Send` decklists INSIDE
//! its thread and never crosses a thread boundary.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use arcana_ai::session::{AutoPass, Stops};
use arcana_core::actions::Action;

use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::types::{CardId, PlayerId};

use crate::{
    contain, CombatSubmission, DeckIdentity, GameCore, PayWish, PlayerProfile, StateResponse, Suggestion,
};

/// Code alphabet: uppercase, no visually-ambiguous glyphs (O/0, I/1/L).
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 4;

/// Constant-time string equality for token checks (W-4): no early exit, so a
/// guess can't be refined by response timing. Length difference folds into the
/// accumulator instead of short-circuiting.
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= (x ^ y) as usize;
    }
    diff == 0
}

/// Lifecycle of a networked match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchStatus {
    /// Host has created it; waiting for a guest to join.
    Lobby,
    /// Both seats filled; the game is live.
    Active,
    /// The game has ended.
    Over,
}

/// One seat in a networked match (server-private: holds the deck + secret token).
struct SeatSlot {
    filled: bool,
    token: String,
    profile: PlayerProfile,
    identity: DeckIdentity,
    deck: Vec<CardId>,
    /// The address the seat was taken from, for [`MAX_MATCHES_PER_ADDRESS`].
    /// `None` for the host machine itself, and for a seat restored from disk:
    /// a transcript does not keep it.
    from: Option<IpAddr>,
}

impl SeatSlot {
    fn empty() -> Self {
        Self {
            filled: false,
            token: String::new(),
            profile: PlayerProfile { name: String::new() },
            identity: DeckIdentity::default(),
            deck: Vec::new(),
            from: None,
        }
    }
}

/// Serializable snapshot of an open lobby or an in-progress match — everything
/// needed to reconstruct it after a server restart: seat metadata (tokens/decks)
/// plus the replayable action transcript. Written when a lobby opens, again
/// when the guest joins, and by the match thread after each action, when
/// persistence is enabled (`MATCH_STATE_DIR`).
#[derive(Clone, Serialize, Deserialize)]
struct PersistedSeat {
    token: String,
    name: String,
    identity: DeckIdentity,
    /// The deck by card name, in the order it is given to the engine (the
    /// order decides the shuffle). Ids are not kept: they move when cards are
    /// added to the catalog, and a restart is when a new catalog arrives.
    #[serde(deserialize_with = "deck_by_name")]
    deck: Vec<String>,
}

/// Reads [`PersistedSeat::deck`], and says what is wrong with a transcript
/// from before decks were stored by name: its ids were another catalog's, and
/// nothing in the file says which.
fn deck_by_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Names(Vec<String>),
        Ids(Vec<CardId>),
    }
    match Stored::deserialize(d)? {
        Stored::Names(names) => Ok(names),
        Stored::Ids(_) => Err(serde::de::Error::custom(
            "its decks are stored by card id, which this version cannot check against its cards")),
    }
}

/// A deck as a transcript stores it.
fn deck_names(reg: &CardRegistry, deck: &[CardId]) -> Vec<String> {
    deck.iter().map(|c| reg.get(*c)
        .and_then(|d| reg.interner().resolve(d.name)).unwrap_or("").to_string()).collect()
}

/// A stored deck as this build's cards, or the name it has no card for.
fn deck_ids(reg: &CardRegistry, names: &[String]) -> Result<Vec<CardId>, String> {
    names.iter().map(|n| reg.card_id_by_name(n)
        .ok_or_else(|| format!("this version has no card named {n:?}"))).collect()
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedMatch {
    code: String,
    /// The commit the server that wrote this was built from. Absent in
    /// transcripts written before it was kept. It is named when a transcript
    /// cannot be restored, since a replay only goes the same way on an engine
    /// that still plays the same way.
    #[serde(default)]
    commit: String,
    seed: u64,
    /// The seat that takes the first turn, chosen when the guest joins and
    /// absent in a lobby's file. Absent too in a match's file from before it
    /// was chosen, when the host always went first, and read so. A server from
    /// before then does not know the field and replays every match with the
    /// host first: where the guest went first it will most likely find a move
    /// that is not legal and refuse the match, but it could take up another
    /// game and not notice. That is accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first: Option<PlayerId>,
    /// The filled seats, in seat order: the host's alone while it is a lobby.
    seats: Vec<PersistedSeat>,
    actions: Vec<Action>,
    /// Were the players asked to order their triggered abilities? Absent in a
    /// transcript from before they were, which is replayed without
    /// ([`GameRecord::asks_order`](arcana_core::record::GameRecord::asks_order)).
    #[serde(default)]
    asks_order: bool,
    /// Each seat's level, indexed by seat. Absent in transcripts written
    /// before it was persisted; a single level in those written while it was
    /// one per match, when it applied to both seats.
    #[serde(default, deserialize_with = "seat_levels")]
    auto_pass: [PersistedAutoPass; 2],
    /// Each seat's stops in [`Stops::code`]'s form, indexed by seat. Empty in
    /// transcripts written before stops existed, which load as the default.
    #[serde(default)]
    stops: [String; 2],
}

/// A persisted seat's stops: the default when absent or unreadable.
fn stops_of(code: &str) -> Stops {
    Stops::from_code(code).unwrap_or_default()
}

/// Reads [`PersistedMatch::auto_pass`] in either stored shape: a level per
/// seat, or one level shared by both.
fn seat_levels<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[PersistedAutoPass; 2], D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        PerSeat([PersistedAutoPass; 2]),
        Shared(PersistedAutoPass),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::PerSeat(levels) => levels,
        Stored::Shared(level) => [level; 2],
    })
}

/// [`AutoPass`] as a transcript stores it, in the API's wire values
/// (arcana-ai's type carries no serde). The replay does not need it, since
/// every auto-pass is a recorded action; it is each player's setting, which a
/// restored match would otherwise lose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PersistedAutoPass {
    #[default]
    Default,
    FullControl,
}

impl From<AutoPass> for PersistedAutoPass {
    fn from(level: AutoPass) -> Self {
        match level {
            AutoPass::Default => Self::Default,
            AutoPass::FullControl => Self::FullControl,
        }
    }
}

impl From<PersistedAutoPass> for AutoPass {
    fn from(level: PersistedAutoPass) -> Self {
        match level {
            PersistedAutoPass::Default => Self::Default,
            PersistedAutoPass::FullControl => Self::FullControl,
        }
    }
}

/// A match or lobby on disk that was not restored at startup. Its file is
/// kept as it was, for the build that wrote it, and its code is not given out
/// while the file is there. For whoever runs the server: a player who asks
/// after the code is told only that it was not restored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unrestored {
    pub code: String,
    /// In seat order; empty when the file could not be read.
    pub players: Vec<String>,
    pub why: String,
    pub file: PathBuf,
}

/// Where + what a match thread writes after each action (the `actions` are
/// refreshed from the live game before each write). `None` when persistence is off.
type PersistWriter = (PathBuf, PersistedMatch);

/// Write a transcript to `path`. Atomic (W-5): temp + rename, so a crash
/// mid-write can't leave a torn transcript that silently fails to restore on
/// the next startup. A failure is logged; the lobby or match goes on in memory.
fn write_transcript(path: &Path, pm: &PersistedMatch, what: &str) {
    let Ok(json) = serde_json::to_string(pm) else { return };
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp, &json).and_then(|()| std::fs::rename(&tmp, path)) {
        eprintln!("[arcana-web] {what}: transcript persist failed: {e}");
    }
}

/// A command to a per-match game thread. The acting `seat` is already
/// authenticated by the coordinator; each carries a oneshot reply. Private — the
/// async layer talks to a match only through [`MatchSender`].
enum MatchCmd {
    State { seat: PlayerId, reply: oneshot::Sender<Result<StateResponse, String>> },
    Action { seat: PlayerId, index: usize, reply: oneshot::Sender<Result<StateResponse, String>> },
    Combat { seat: PlayerId, sub: CombatSubmission, reply: oneshot::Sender<Result<StateResponse, String>> },
    AutoTap { seat: PlayerId, target: ObjectId, wish: Option<PayWish>, reply: oneshot::Sender<Result<StateResponse, String>> },
    Play { seat: PlayerId, plan: Vec<Action>, reply: oneshot::Sender<Result<StateResponse, String>> },
    Activate { seat: PlayerId, source: ObjectId, keep: Option<Vec<ObjectId>>, reply: oneshot::Sender<Result<StateResponse, String>> },
    Bottom { seat: PlayerId, ids: Vec<ObjectId>, reply: oneshot::Sender<Result<StateResponse, String>> },
    SetAutoPass { seat: PlayerId, level: arcana_ai::session::AutoPass, stops: Option<Stops>, reply: oneshot::Sender<Result<StateResponse, String>> },
    PassUntil { seat: PlayerId, target: arcana_ai::session::PassUntil, reply: oneshot::Sender<Result<StateResponse, String>> },
    /// `held` is the asker's leave to have this worked out; it is given back
    /// when the work is done, whether or not the asker is still there.
    Suggest { seat: PlayerId, deep: bool, held: Box<dyn Send>, reply: oneshot::Sender<Vec<Suggestion>> },
}

/// Drives ONE match's [`GameCore`] on its own thread. Exits when the sender is
/// dropped (the match left / pruned), releasing the `GameCore`. Heavy work here
/// (suggest rollouts) is isolated to this thread.
fn run_match(
    code: String, mut core: GameCore, mut rx: mpsc::UnboundedReceiver<MatchCmd>,
    persist: Option<PersistWriter>,
) {
    // Panic containment (W-3): every arm goes through `contain`, so an engine
    // invariant panic answers ONE request with an error instead of killing the
    // thread (which read as "the match has ended" to both clients, with no log).
    let what = format!("match {code}");
    while let Some(cmd) = rx.blocking_recv() {
        // A command that can change the game state or the persisted auto-pass
        // level → re-persist the transcript.
        let mutating = matches!(cmd,
            MatchCmd::Action { .. } | MatchCmd::Combat { .. } | MatchCmd::AutoTap { .. }
            | MatchCmd::Play { .. } | MatchCmd::Activate { .. } | MatchCmd::Bottom { .. }
            | MatchCmd::SetAutoPass { .. } | MatchCmd::PassUntil { .. });
        match cmd {
            MatchCmd::State { seat, reply } => {
                let _ = reply.send(contain(&what, || Ok(core.snapshot_for(seat))));
            }
            MatchCmd::Action { seat, index, reply } => {
                let _ = reply.send(contain(&what,
                    || core.apply_index_for(seat, index).map_err(|e| e.to_string())));
            }
            MatchCmd::Combat { seat, sub, reply } => {
                let _ = reply.send(contain(&what,
                    || core.apply_combat_for(seat, sub).map_err(|e| e.to_string())));
            }
            MatchCmd::AutoTap { seat, target, wish, reply } => {
                let _ = reply.send(contain(&what, || match &wish {
                    None => core.auto_tap_and_cast_for(seat, target),
                    Some(wish) => core.ways_to_cast_paying(seat, target, wish),
                }.map_err(|e| e.to_string())));
            }
            MatchCmd::Play { seat, plan, reply } => {
                let _ = reply.send(contain(&what,
                    || core.apply_plan_for(seat, &plan).map_err(|e| e.to_string())));
            }
            MatchCmd::Activate { seat, source, keep, reply } => {
                let _ = reply.send(contain(&what, || match &keep {
                    None => core.auto_tap_and_activate_for(seat, source),
                    Some(keep) => core.ways_to_activate_keeping(seat, source, keep),
                }.map_err(|e| e.to_string())));
            }
            MatchCmd::Bottom { seat, ids, reply } => {
                let _ = reply.send(contain(&what,
                    || core.bottom_cards_for(seat, ids).map_err(|e| e.to_string())));
            }
            MatchCmd::SetAutoPass { seat, level, stops, reply } => {
                let _ = reply.send(contain(&what, || {
                    core.set_auto_pass_for(seat, level);
                    if let Some(stops) = stops {
                        core.set_stops_for(seat, stops);
                    }
                    Ok(core.snapshot_for(seat))
                }));
            }
            MatchCmd::PassUntil { seat, target, reply } => {
                let _ = reply.send(contain(&what,
                    || Ok(core.pass_until_for(seat, target))));
            }
            MatchCmd::Suggest { seat, deep, held, reply } => {
                let found = contain(&what, || Ok(core.suggest_for(seat, deep))).unwrap_or_default();
                // Before the answer, so that whoever has it can ask again.
                drop(held);
                let _ = reply.send(found);
            }
        }
        if mutating {
            if let Some((path, meta)) = persist.as_ref() {
                let mut pm = meta.clone();
                pm.actions = core.record().actions.clone();
                pm.asks_order = core.record().asks_order;
                pm.auto_pass = [0, 1].map(|seat| core.auto_pass_for(seat).into());
                pm.stops = [0, 1].map(|seat| core.stops_for(seat).code());
                write_transcript(path, &pm, &what);
            }
        }
    }
}

/// A handle to one match's game thread, returned by [`Matches::route`] after
/// authentication. Encapsulates the oneshot round-trip so callers never see
/// [`MatchCmd`] and never hold the registry lock across the await. A send/recv
/// failure means the match thread is gone (left / reaped) → surfaced as an error.
pub struct MatchSender(mpsc::UnboundedSender<MatchCmd>);

impl MatchSender {
    async fn ask(
        &self,
        make: impl FnOnce(oneshot::Sender<Result<StateResponse, String>>) -> MatchCmd,
    ) -> Result<StateResponse, String> {
        let (reply, rx) = oneshot::channel();
        self.0.send(make(reply)).map_err(|_| "the match has ended".to_string())?;
        match rx.await {
            Ok(inner) => inner,
            Err(_) => Err("the match has ended".to_string()),
        }
    }

    pub async fn state(&self, seat: PlayerId) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::State { seat, reply }).await
    }
    pub async fn action(&self, seat: PlayerId, index: usize) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::Action { seat, index, reply }).await
    }
    pub async fn combat(&self, seat: PlayerId, sub: CombatSubmission) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::Combat { seat, sub, reply }).await
    }
    pub async fn auto_tap(&self, seat: PlayerId, target: ObjectId, wish: Option<PayWish>) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::AutoTap { seat, target, wish, reply }).await
    }
    pub async fn play(&self, seat: PlayerId, plan: Vec<Action>) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::Play { seat, plan, reply }).await
    }
    pub async fn activate(&self, seat: PlayerId, source: ObjectId, keep: Option<Vec<ObjectId>>) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::Activate { seat, source, keep, reply }).await
    }
    pub async fn bottom(&self, seat: PlayerId, ids: Vec<ObjectId>) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::Bottom { seat, ids, reply }).await
    }
    pub async fn set_auto_pass(
        &self, seat: PlayerId, level: arcana_ai::session::AutoPass, stops: Option<Stops>,
    ) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::SetAutoPass { seat, level, stops, reply }).await
    }
    pub async fn pass_until(
        &self, seat: PlayerId, target: arcana_ai::session::PassUntil,
    ) -> Result<StateResponse, String> {
        self.ask(|reply| MatchCmd::PassUntil { seat, target, reply }).await
    }
    /// `held` is kept until the suggestions are worked out and dropped then,
    /// even if nobody waits for the answer: the server's limits on this work
    /// ride in it.
    pub async fn suggest(&self, seat: PlayerId, deep: bool, held: impl Send + 'static) -> Vec<Suggestion> {
        let (reply, rx) = oneshot::channel();
        if self.0.send(MatchCmd::Suggest { seat, deep, held: Box::new(held), reply }).is_err() {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }
}

/// One networked match: its lobby slots and, once a guest joins, a SENDER to the
/// match's game thread (the [`GameCore`] lives on that thread, not here).
struct NetMatch {
    code: String,
    status: MatchStatus,
    seed: u64,
    /// Monotonic creation order — recency key for [`Matches::make_room`] (no clock).
    seq: u64,
    seats: [SeatSlot; 2],
    /// Command channel to this match's game thread. `None` until a guest joins
    /// (the thread + `GameCore` are created then). Dropping it stops the thread.
    tx: Option<mpsc::UnboundedSender<MatchCmd>>,
    /// Last contact time per seat (monotonic). Bumped on any authenticated
    /// command ([`Matches::route`]), by the open WebSocket's keepalive
    /// ([`Matches::touch`]), and for a lobby's host by each [`Matches::info`]
    /// poll. A filled seat that goes silent past the reap timeout is treated as
    /// vanished, and [`Matches::reap_stale`] drops the match so the present
    /// player isn't frozen forever, or the lobby nobody is waiting on.
    last_seen: [Instant; 2],
}

/// The credentials a client keeps after creating/joining: which match, which
/// seat, and the secret token that authorizes acting as that seat.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeatCredentials {
    pub code: String,
    pub seat: PlayerId,
    pub token: String,
}

/// Public lobby snapshot (no decks, no tokens) — what a client polls to see
/// whether the opponent has joined and who's across the table.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LobbyInfo {
    pub code: String,
    pub status: MatchStatus,
    pub seats: Vec<SeatInfo>,
}

/// Public per-seat info for [`LobbyInfo`] (presentation only).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SeatInfo {
    pub filled: bool,
    pub name: String,
    pub identity: DeckIdentity,
}

/// The most matches and lobbies kept at once. Each started match is a thread
/// and a game in memory, and a file when matches are kept on disk. A new
/// lobby past this takes the place of the oldest lobby nobody has joined; when
/// every place is a game being played, it is refused. Sixty-four is far more
/// tables than a server on a home network seats, and few enough threads and
/// games for a small machine.
pub const MAX_MATCHES: usize = 64;

/// The most matches and lobbies one address on the network may have a seat in
/// at once, so that one guest cannot take all [`MAX_MATCHES`] places. Four
/// leaves room for a few tabs, or a few players behind one address. The
/// machine the server runs on is not counted: whoever is at it runs the
/// server.
pub const MAX_MATCHES_PER_ADDRESS: usize = 4;

/// The most characters in a player's name, a deck's name or its archetype.
/// They are kept in memory, written to the match's file after every move and
/// sent to anyone who asks about the lobby. The pages give no name this long.
pub const MAX_NAME_CHARS: usize = 80;

/// Why [`Matches::create_from`] or [`Matches::join_from`] said no.
#[derive(Debug)]
pub struct Refusal {
    /// The request was sound and a limit was in its way: asking again later
    /// can succeed.
    pub limit: bool,
    pub why: String,
}

impl Refusal {
    fn limit(why: String) -> Self { Self { limit: true, why } }
}

impl From<String> for Refusal {
    fn from(why: String) -> Self { Self { limit: false, why } }
}

/// The names a seat brings are within [`MAX_NAME_CHARS`].
fn check_names(profile: &PlayerProfile, identity: &DeckIdentity) -> Result<(), String> {
    for (what, text) in [("a player's name", &profile.name), ("a deck's name", &identity.name),
                         ("a deck's archetype", &identity.archetype)] {
        let n = text.chars().count();
        if n > MAX_NAME_CHARS {
            return Err(format!("{what} may have at most {MAX_NAME_CHARS} characters; got {n}"));
        }
    }
    Ok(())
}

/// The registry of networked matches. One per server, owned by the game worker.
pub struct Matches {
    reg: &'static CardRegistry,
    by_code: HashMap<String, NetMatch>,
    /// splitmix64 state for join codes (no `rand` dependency), and for game
    /// seeds unless [`Self::with_secret_seeds`] was asked for.
    rng: u64,
    /// Draw each game's seed from the operating system. See
    /// [`Self::with_secret_seeds`].
    secret_seeds: bool,
    /// Monotonic match-creation counter (recency for [`make_room`](Self::make_room)).
    next_seq: u64,
    /// When set, open lobbies and Active matches are persisted here (one
    /// `<code>.json` transcript each) and reloaded on startup, so a restart
    /// drops neither a live game nor the code a waiting host has shared.
    state_dir: Option<PathBuf>,
    /// What was in `state_dir` at startup and was not restored, by code.
    unrestored: BTreeMap<String, Unrestored>,
}

impl Matches {
    /// `seed` initializes the code/token RNG (the server passes a time seed).
    /// `state_dir`, when set, enables on-disk match persistence + startup resume.
    pub fn new(reg: &'static CardRegistry, seed: u64, state_dir: Option<PathBuf>) -> Self {
        let mut m = Self {
            reg, by_code: HashMap::new(), rng: seed | 1, secret_seeds: false, next_seq: 0, state_dir,
            unrestored: BTreeMap::new(),
        };
        m.load_persisted();
        m
    }

    /// Draw each new game's seed from the operating system and not from the
    /// stream that makes the join codes. A seed fixes both players'
    /// shuffles and is never sent to a client, but the codes are public and
    /// the stream starts from the server's clock: a few codes and a rough
    /// start time were enough to work a seed out (roadmap A1.5gl). The
    /// server asks for this; a test that needs the same game twice does not.
    pub fn with_secret_seeds(mut self) -> Self {
        self.secret_seeds = true;
        self
    }

    /// The matches and lobbies startup found on disk and did not restore.
    pub fn unrestored(&self) -> Vec<Unrestored> { self.unrestored.values().cloned().collect() }

    /// Why there is no match under `code`, for whoever holds the code.
    pub fn absent(&self, code: &str) -> String {
        if self.unrestored.contains_key(code) {
            "the server restarted and could not restore this match; whoever runs it can see why on its front page"
        } else {
            "no match with that code"
        }.to_string()
    }

    /// Was [`Self::with_secret_seeds`] asked for?
    pub fn secret_seeds(&self) -> bool { self.secret_seeds }

    /// Path of a match's persistence file (`<state_dir>/<code>.json`), if enabled.
    fn persist_path(&self, code: &str) -> Option<PathBuf> {
        self.state_dir.as_ref().map(|d| d.join(format!("{code}.json")))
    }

    /// Build the per-match transcript writer handed to its game thread (or `None`
    /// when persistence is off). It records the filled seats only, so a lobby's
    /// transcript holds its host alone.
    fn persist_writer(&self, code: &str, seed: u64, first: Option<PlayerId>, seats: &[SeatSlot; 2]) -> Option<PersistWriter> {
        let path = self.persist_path(code)?;
        let pseats = seats.iter().filter(|s| s.filled).map(|s| PersistedSeat {
            token: s.token.clone(),
            name: s.profile.name.clone(),
            identity: s.identity.clone(),
            deck: deck_names(self.reg, &s.deck),
        }).collect();
        Some((path, PersistedMatch {
            code: code.to_string(), commit: env!("ARCANA_COMMIT").to_string(),
            seed, first, seats: pseats, actions: Vec::new(), asks_order: true,
            auto_pass: Default::default(),
            stops: Default::default(),
        }))
    }

    /// Delete a match's or lobby's persistence file (on leave / reap / prune).
    fn del_persist(&self, code: &str) {
        if let Some(p) = self.persist_path(code) {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Spawn a match's game thread. `actions` empty → a fresh game; non-empty →
    /// resume by replaying the transcript, in which `asks_order` says whether
    /// the players were asked to order their triggers. `auto_pass` is each seat's level,
    /// `stops` each seat's stops.
    /// The `GameCore` (`!Send` via bots, though two-human has none) is BUILT
    /// INSIDE the thread from `Send` inputs.
    fn spawn_match(
        reg: &'static CardRegistry, seed: u64, deck0: Vec<CardId>, deck1: Vec<CardId>, first: PlayerId,
        actions: Vec<Action>, asks_order: bool, auto_pass: [AutoPass; 2], stops: [Stops; 2], code: &str,
        persist: Option<PersistWriter>,
    ) -> Result<mpsc::UnboundedSender<MatchCmd>, String> {
        let (tx, rx) = mpsc::unbounded_channel::<MatchCmd>();
        let (built_tx, built_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        let code = code.to_string();
        std::thread::Builder::new()
            .name(format!("match-{code}"))
            .spawn(move || {
                // The build can fail (a persisted transcript whose moves this
                // engine does not allow) or panic. Contain a panic so the
                // failure is logged and the thread exits cleanly rather than
                // unwinding through a poisoned-lock cascade upstream (W-3).
                let built = crate::contain(&format!("match {code} (build)"), || {
                    let mut core = if actions.is_empty() {
                        GameCore::new_two_human(reg, seed, deck0, deck1, first)
                    } else {
                        GameCore::resume_two_human(reg, seed, deck0, deck1, first, &actions, asks_order)?
                    };
                    for (seat, level) in (0..).zip(auto_pass) {
                        core.set_auto_pass_for(seat, level);
                    }
                    for (seat, chosen) in (0..).zip(stops) {
                        core.set_stops_for(seat, chosen);
                    }
                    Ok(core)
                });
                match built {
                    Ok(core) => {
                        let _ = built_tx.send(Ok(()));
                        run_match(code, core, rx, persist);
                    }
                    Err(e) => { let _ = built_tx.send(Err(e)); }
                }
            })
            .map_err(|e| format!("couldn't start the match thread: {e}"))?;
        // Wait for the game to be built, so a match whose build failed is
        // never handed out as a live one. A fresh game builds at once; a
        // restored one replays its transcript, at startup.
        built_rx.recv().map_err(|_| "the match thread ended before its game was built".to_string())??;
        Ok(tx)
    }

    /// Reload persisted lobbies and in-progress matches from `state_dir` at startup.
    fn load_persisted(&mut self) {
        let Some(dir) = self.state_dir.clone() else { return; };
        let _ = std::fs::create_dir_all(&dir);
        let Ok(entries) = std::fs::read_dir(&dir) else { return; };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            // A file that is not restored is a match its players lose — say
            // so instead of vanishing it silently (W-5).
            let read = std::fs::read_to_string(&path).map_err(|e| format!("its file cannot be read: {e}"))
                .and_then(|text| serde_json::from_str::<PersistedMatch>(&text)
                    .map_err(|e| format!("its file is not a match: {e}")));
            let (code, players, why) = match read {
                Ok(pm) => {
                    let code = pm.code.clone();
                    let players = pm.seats.iter().map(|s| s.name.clone()).collect();
                    let by = match pm.commit.as_str() {
                        "" => "an earlier build".to_string(),
                        commit if commit == env!("ARCANA_COMMIT") => "this build".to_string(),
                        commit => format!("build {commit}; this is {}", env!("ARCANA_COMMIT")),
                    };
                    let Err(why) = self.restore(pm) else { continue };
                    (code, players, format!("{why} (written by {by})"))
                }
                Err(why) => (path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), Vec::new(), why),
            };
            eprintln!("[arcana-web] match {code} was not restored: {why}. Its file is kept: {}", path.display());
            self.unrestored.insert(code.clone(), Unrestored { code, players, why, file: path });
        }
    }

    /// Reconstruct one lobby or match from its persisted transcript. A lobby
    /// (the host's seat alone) reopens under its code; a match gets a resuming
    /// game thread and is re-registered Active. An error is why neither can
    /// be done, and leaves nothing registered.
    fn restore(&mut self, pm: PersistedMatch) -> Result<(), String> {
        // The decks as this build's cards. A card this catalog does not have
        // ends the restore: the game cannot be the one that was being played.
        let decks: Vec<Vec<CardId>> =
            pm.seats.iter().map(|ps| deck_ids(self.reg, &ps.deck)).collect::<Result<_, _>>()?;
        let seat_of = |(ps, deck): (&PersistedSeat, &Vec<CardId>)| SeatSlot {
            filled: true,
            token: ps.token.clone(),
            profile: PlayerProfile { name: ps.name.clone() },
            identity: ps.identity.clone(),
            deck: deck.clone(),
            from: None,
        };
        let (status, seats, tx) = match (pm.seats.as_slice(), decks.as_slice()) {
            ([host], [d]) => (MatchStatus::Lobby, [seat_of((host, d)), SeatSlot::empty()], None),
            ([s0, s1], [d0, d1]) => {
                let seats = [seat_of((s0, d0)), seat_of((s1, d1))];
                let (deck0, deck1) = (seats[0].deck.clone(), seats[1].deck.clone());
                let first = pm.first.unwrap_or(0);
                if first > 1 { return Err(format!("it says seat {first} went first, of two")); }
                let persist = self.persist_writer(&pm.code, pm.seed, Some(first), &seats);
                let tx = Self::spawn_match(
                    self.reg, pm.seed, deck0, deck1, first, pm.actions, pm.asks_order, pm.auto_pass.map(AutoPass::from),
                    pm.stops.each_ref().map(|c| stops_of(c)), &pm.code, persist)?;
                (MatchStatus::Active, seats, Some(tx))
            }
            (other, _) => return Err(format!("it has {} seats", other.len())),
        };
        let seq = self.next_seq;
        self.next_seq += 1;
        self.by_code.insert(pm.code.clone(), NetMatch {
            code: pm.code,
            status,
            seed: pm.seed,
            seq,
            seats,
            tx,
            // However long the server was down, a restored seat counts as seen
            // now, so a lobby's host has a whole timeout to poll again.
            last_seen: [Instant::now(); 2],
        });
        Ok(())
    }

    /// Make room for one more lobby: drop finished (`Over`) matches outright,
    /// then, while [`MAX_MATCHES`] places are taken, the oldest lobby nobody
    /// has joined. A game being played is never dropped: when every place is
    /// one, there is no room and the answer is `false`. Called before opening
    /// a new match. Deterministic (recency by creation `seq`, no wall clock).
    fn make_room(&mut self) -> bool {
        let over: Vec<String> = self.by_code.iter()
            .filter(|(_, m)| m.status == MatchStatus::Over)
            .map(|(c, _)| c.clone())
            .collect();
        self.by_code.retain(|_, m| m.status != MatchStatus::Over);
        for code in &over {
            self.del_persist(code);
        }
        let mut lobbies: Vec<(u64, String)> = self.by_code.iter()
            .filter(|(_, m)| m.status == MatchStatus::Lobby)
            .map(|(c, m)| (m.seq, c.clone()))
            .collect();
        lobbies.sort_by_key(|(seq, _)| *seq);
        let mut oldest = lobbies.into_iter();
        while self.by_code.len() >= MAX_MATCHES {
            let Some((_, code)) = oldest.next() else { return false };
            self.by_code.remove(&code);
            self.del_persist(&code);
        }
        true
    }

    /// How many matches and lobbies still going, other than `but`, `from` has
    /// a seat in. An address on this machine is not counted.
    fn held_by(&self, from: Option<IpAddr>, but: Option<&str>) -> usize {
        let Some(addr) = from.filter(|a| !a.is_loopback()) else { return 0 };
        self.by_code.values()
            .filter(|m| m.status != MatchStatus::Over && Some(m.code.as_str()) != but)
            .filter(|m| m.seats.iter().any(|s| s.filled && s.from == Some(addr)))
            .count()
    }

    /// `from` may take a seat in one more match, or why not.
    fn check_address(&self, from: Option<IpAddr>, but: Option<&str>) -> Result<(), Refusal> {
        if self.held_by(from, but) >= MAX_MATCHES_PER_ADDRESS {
            return Err(Refusal::limit(format!(
                "this address already has a seat in {MAX_MATCHES_PER_ADDRESS} matches, the most allowed; \
                 leave one, or let it finish, to open another")));
        }
        Ok(())
    }

    /// Leave (or cancel) a match: the requesting seat must own its token. The
    /// whole match is removed — a host cancels an unjoined lobby, or a player
    /// bows out of a live game (the opponent's next poll then reports the match
    /// is gone).
    pub fn leave(&mut self, code: &str, seat: PlayerId, token: &str) -> Result<(), String> {
        let m = self.by_code.get(code).ok_or_else(|| self.absent(code))?;
        let ok = m.seats.get(seat as usize)
            .is_some_and(|s| s.filled && ct_eq(&s.token, token));
        if !ok {
            return Err("not authorized for this seat".to_string());
        }
        self.by_code.remove(code);
        self.del_persist(code);
        Ok(())
    }

    fn next_rand(&mut self) -> u64 {
        // splitmix64.
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Seat-secret token: 128 bits of OS entropy (W-4). Join codes stay on
    /// the fast splitmix stream (they're public); the auth token must not be
    /// derivable from a timestamp-seeded generator, and neither must a game
    /// seed ([`Self::game_seed`]).
    fn token(&mut self) -> String {
        let mut b = [0u8; 16];
        getrandom::getrandom(&mut b).expect("OS entropy unavailable");
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// The seed of a new game: 64 bits of OS entropy when the server asked
    /// for secret seeds, the next output of the code stream otherwise.
    fn game_seed(&mut self) -> u64 {
        if !self.secret_seeds { return self.next_rand(); }
        let mut b = [0u8; 8];
        getrandom::getrandom(&mut b).expect("OS entropy unavailable");
        u64::from_le_bytes(b)
    }

    /// A code no match has, and no file either: a match that was not restored
    /// keeps its file, and a new match of that code would write over it.
    fn fresh_code(&mut self) -> String {
        loop {
            let mut n = self.next_rand();
            let mut code = String::with_capacity(CODE_LEN);
            for _ in 0..CODE_LEN {
                code.push(CODE_ALPHABET[(n % CODE_ALPHABET.len() as u64) as usize] as char);
                n /= CODE_ALPHABET.len() as u64;
            }
            let on_disk = self.persist_path(&code).is_some_and(|p| p.exists());
            if !on_disk && !self.by_code.contains_key(&code) {
                return code;
            }
        }
    }

    /// Host a new match: take seat 0 with `deck`, open a lobby, and return the
    /// host's seat credentials (the code to share + the secret token).
    pub fn create(
        &mut self, profile: PlayerProfile, identity: DeckIdentity, deck: Vec<CardId>,
    ) -> Result<SeatCredentials, String> {
        self.create_from(None, profile, identity, deck).map_err(|r| r.why)
    }

    /// [`Self::create`] for a host at the address `from`, held to
    /// [`MAX_MATCHES_PER_ADDRESS`].
    pub fn create_from(
        &mut self, from: Option<IpAddr>, profile: PlayerProfile, identity: DeckIdentity, deck: Vec<CardId>,
    ) -> Result<SeatCredentials, Refusal> {
        crate::validate_deck(self.reg, &deck)?;
        check_names(&profile, &identity)?;
        self.check_address(from, None)?;
        if !self.make_room() {
            return Err(Refusal::limit(format!(
                "the server is full: all {MAX_MATCHES} of its matches are being played; try again when one ends")));
        }
        let code = self.fresh_code();
        let token = self.token();
        let seed = self.game_seed();
        let seq = self.next_seq;
        self.next_seq += 1;
        let host = SeatSlot {
            filled: true, token: token.clone(), profile, identity, deck, from,
        };
        self.by_code.insert(code.clone(), NetMatch {
            code: code.clone(),
            status: MatchStatus::Lobby,
            seed,
            seq,
            seats: [host, SeatSlot::empty()],
            tx: None,
            last_seen: [Instant::now(); 2],
        });
        // Persisted from the start, so the code the host shares outlives a
        // restart while the host's Stage keeps polling.
        if let Some((path, pm)) = self.persist_writer(&code, seed, None, &self.by_code[&code].seats) {
            write_transcript(&path, &pm, &format!("lobby {code}"));
        }
        Ok(SeatCredentials { code, seat: 0, token })
    }

    /// Join an open lobby by `code`, taking seat 1 with `deck`. Builds the
    /// two-human game (both decks now known), who goes first decided by
    /// [`crate::coin_flip`], and flips the match to Active.
    pub fn join(
        &mut self, code: &str, profile: PlayerProfile, identity: DeckIdentity, deck: Vec<CardId>,
    ) -> Result<SeatCredentials, String> {
        self.join_from(None, code, profile, identity, deck).map_err(|r| r.why)
    }

    /// [`Self::join`] for a guest at the address `from`, held to
    /// [`MAX_MATCHES_PER_ADDRESS`]. A lobby the same address opened is not
    /// counted twice.
    pub fn join_from(
        &mut self, from: Option<IpAddr>, code: &str, profile: PlayerProfile, identity: DeckIdentity,
        deck: Vec<CardId>,
    ) -> Result<SeatCredentials, Refusal> {
        crate::validate_deck(self.reg, &deck)?;
        check_names(&profile, &identity)?;
        let token = self.token();
        if !self.by_code.contains_key(code) { return Err(self.absent(code).into()); }
        self.check_address(from, Some(code))?;
        let m = self.by_code.get_mut(code).unwrap();
        if m.status != MatchStatus::Lobby {
            return Err("that match has already started".to_string().into());
        }
        if m.seats[1].filled {
            return Err("that match is full".to_string().into());
        }
        m.seats[1] = SeatSlot {
            filled: true, token: token.clone(), profile, identity, deck, from,
        };
        // Gather (immutable) then spawn the game thread — a fresh two-human game.
        let (reg, seed) = (self.reg, self.by_code[code].seed);
        let m_ref = &self.by_code[code];
        let (deck0, deck1) = (m_ref.seats[0].deck.clone(), m_ref.seats[1].deck.clone());
        let first = crate::coin_flip(seed);
        let persist = self.persist_writer(code, seed, Some(first), &m_ref.seats);
        let kickoff = persist.clone();
        let tx = match Self::spawn_match(
            reg, seed, deck0, deck1, first, Vec::new(), true, [AutoPass::default(); 2], [Stops::default(); 2],
            code, persist) {
            Ok(tx) => tx,
            Err(e) => {
                // Roll the lobby back so the guest can retry (spawn failure is
                // an OS-resource condition, not a game error).
                self.by_code.get_mut(code).unwrap().seats[1] = SeatSlot::empty();
                return Err(e.into());
            }
        };
        // The match's transcript replaces the lobby's now, not at the first
        // action, so a restart in between restores the match the guest joined.
        if let Some((path, pm)) = &kickoff {
            write_transcript(path, pm, &format!("match {code}"));
        }
        let m = self.by_code.get_mut(code).unwrap();
        m.tx = Some(tx);
        m.status = MatchStatus::Active;
        m.last_seen = [Instant::now(); 2]; // both present at kickoff
        Ok(SeatCredentials { code: code.to_string(), seat: 1, token })
    }

    /// Public lobby info for `code` (presentation only — no decks/tokens), or
    /// `None` if there's no such match.
    pub fn info(&mut self, code: &str) -> Option<LobbyInfo> {
        let m = self.by_code.get_mut(code)?;
        // A waiting host polls this; while the match is still a lobby, the
        // poll is how the host is seen, so the reaper only drops a lobby
        // nobody is waiting on.
        if m.status == MatchStatus::Lobby {
            m.last_seen[0] = Instant::now();
        }
        Some(LobbyInfo {
            code: m.code.clone(),
            status: m.status,
            seats: m.seats.iter().map(|s| SeatInfo {
                filled: s.filled,
                name: s.profile.name.clone(),
                identity: s.identity.clone(),
            }).collect(),
        })
    }

    /// Authenticate `(code, seat, token)` and return a [`MatchSender`] to the
    /// match's game thread. The caller (an async handler) sends/awaits AFTER
    /// releasing the registry lock — no lock is held across the await.
    pub fn route(&mut self, code: &str, seat: PlayerId, token: &str)
        -> Result<MatchSender, String>
    {
        if !self.by_code.contains_key(code) { return Err(self.absent(code)); }
        let m = self.by_code.get_mut(code).unwrap();
        let ok = m.seats.get(seat as usize)
            .is_some_and(|s| s.filled && ct_eq(&s.token, token));
        if !ok {
            return Err("not authorized for this seat".to_string());
        }
        if let Some(t) = m.last_seen.get_mut(seat as usize) {
            *t = Instant::now(); // this seat is alive
        }
        m.tx.clone()
            .map(MatchSender)
            .ok_or_else(|| "that match has not started yet".to_string())
    }

    /// Keepalive: mark `seat` alive (the open WebSocket calls this on a timer so a
    /// connected-but-quiet client isn't reaped between game actions). Unauthenticated
    /// — the socket was already token-checked on connect. `false` when the
    /// match is no longer there, so the socket has nothing left to wait for.
    pub fn touch(&mut self, code: &str, seat: PlayerId) -> bool {
        let Some(m) = self.by_code.get_mut(code) else { return false };
        if let Some(t) = m.last_seen.get_mut(seat as usize) {
            *t = Instant::now();
        }
        true
    }

    /// Drop every Active match with a filled seat that hasn't been seen within
    /// `timeout` (a vanished player), and every lobby whose host hasn't polled
    /// [`info`](Self::info) within it (an abandoned lobby), returning the
    /// removed codes so the caller can notify the surviving client (its next
    /// fetch 404s → an `ended` notice). Dropping the entry drops the match's
    /// command sender, ending its game thread.
    pub fn reap_stale(&mut self, timeout: Duration) -> Vec<String> {
        let now = Instant::now();
        let stale: Vec<String> = self.by_code.iter()
            .filter(|(_, m)| matches!(m.status, MatchStatus::Active | MatchStatus::Lobby))
            .filter(|(_, m)| m.seats.iter().enumerate().any(|(i, s)|
                s.filled && now.duration_since(m.last_seen[i]) > timeout))
            .map(|(c, _)| c.clone())
            .collect();
        for code in &stale {
            self.by_code.remove(code);
            self.del_persist(code);
        }
        stale
    }

    /// Mark a match finished (handlers call this when a pushed view shows
    /// game_over) so [`make_room`](Self::make_room) can reclaim it.
    pub fn mark_over(&mut self, code: &str) {
        if let Some(m) = self.by_code.get_mut(code) {
            m.status = MatchStatus::Over;
        }
    }
}

/// Synchronous round-trips to a match thread, for unit tests (no async runtime).
#[cfg(test)]
impl Matches {
    fn snapshot(&mut self, code: &str, seat: PlayerId, token: &str) -> Result<StateResponse, String> {
        let s = self.route(code, seat, token)?;
        let (reply, rx) = oneshot::channel();
        s.0.send(MatchCmd::State { seat, reply }).map_err(|_| "match ended".to_string())?;
        rx.blocking_recv().map_err(|_| "match ended".to_string())?
    }
    fn action(&mut self, code: &str, seat: PlayerId, token: &str, index: usize) -> Result<StateResponse, String> {
        let s = self.route(code, seat, token)?;
        let (reply, rx) = oneshot::channel();
        s.0.send(MatchCmd::Action { seat, index, reply }).map_err(|_| "match ended".to_string())?;
        rx.blocking_recv().map_err(|_| "match ended".to_string())?
    }
    fn set_auto_pass(&mut self, code: &str, seat: PlayerId, token: &str, level: AutoPass) -> Result<StateResponse, String> {
        self.set_pass(code, seat, token, level, None)
    }
    fn set_pass(&mut self, code: &str, seat: PlayerId, token: &str, level: AutoPass, stops: Option<Stops>) -> Result<StateResponse, String> {
        let s = self.route(code, seat, token)?;
        let (reply, rx) = oneshot::channel();
        s.0.send(MatchCmd::SetAutoPass { seat, level, stops, reply }).map_err(|_| "match ended".to_string())?;
        rx.blocking_recv().map_err(|_| "match ended".to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaked_catalog() -> &'static CardRegistry {
        Box::leak(Box::new(arcana_cards::build_catalog()))
    }

    fn deck(reg: &'static CardRegistry) -> Vec<CardId> {
        arcana_ai::deckeval::sample_deck(reg, crate::DECK_SEED)
    }

    fn profile(name: &str) -> PlayerProfile {
        PlayerProfile { name: name.to_string() }
    }

    /// With secret seeds a game's seed is not an output of the stream that
    /// makes the public join codes, and asking for them changes no code.
    #[test]
    fn a_secret_seed_is_not_on_the_join_code_stream() {
        let reg = leaked_catalog();
        let mut open = Matches::new(reg, 2024, None);
        let mut secret = Matches::new(reg, 2024, None).with_secret_seeds();
        let a = open.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        let b = secret.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        assert_eq!(a.code, b.code, "the first code is the stream's first output either way");

        // What the stream gives next is the open registry's seed, and what
        // someone who knows the stream would guess for the secret one.
        let guess = secret.next_rand();
        assert_eq!(open.by_code[&a.code].seed, guess);
        assert_ne!(secret.by_code[&b.code].seed, guess);

        let again = Matches::new(reg, 2024, None).with_secret_seeds()
            .create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        assert_eq!(again.code, b.code);
    }

    /// Host → join builds an Active two-human game; each seat can poll its own
    /// perspective, and the host sees the guest appear in the lobby info.
    #[test]
    fn create_then_join_starts_a_two_human_game() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 12345, None);

        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        assert_eq!(host.seat, 0);

        // Before anyone joins it's a lobby with seat 1 empty.
        let info = m.info(&host.code).unwrap();
        assert_eq!(info.status, MatchStatus::Lobby);
        assert!(info.seats[0].filled && !info.seats[1].filled);

        let guest = m.join(&host.code, profile("Bob"), DeckIdentity::default(), deck(reg)).unwrap();
        assert_eq!(guest.seat, 1);
        assert_eq!(guest.code, host.code);
        assert_ne!(guest.token, host.token, "each seat gets its own token");

        let info = m.info(&host.code).unwrap();
        assert_eq!(info.status, MatchStatus::Active);
        assert_eq!(info.seats[1].name, "Bob");

        // Both seats can poll their own perspective off the one shared game.
        let s0 = m.snapshot(&host.code, 0, &host.token).unwrap();
        let s1 = m.snapshot(&host.code, 1, &guest.token).unwrap();
        assert_eq!(s0.view.perspective, 0);
        assert_eq!(s1.view.perspective, 1);
        // Exactly one of them is to act; the other is waiting (no actions).
        assert_ne!(s0.view.legal.is_empty(), s1.view.legal.is_empty(),
            "exactly one seat is on the clock");
    }

    /// The reaper drops Active matches whose player vanished and lobbies whose
    /// host stopped polling (stale past the timeout), keeps fresh, just-touched
    /// and just-polled ones, and returns the removed codes so the survivor can
    /// be notified.
    #[test]
    fn reap_stale_drops_vanished_matches_and_abandoned_lobbies() {
        use std::time::Duration;
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 77, None);

        // A lobby older than the timeout survives while its host polls it,
        // and goes once the polling stops.
        let lob = m.create(profile("Solo"), DeckIdentity::default(), deck(reg)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(m.info(&lob.code).is_some(), "the waiting host polls");
        assert!(m.reap_stale(Duration::from_millis(100)).is_empty(), "a polled lobby is kept");
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(m.reap_stale(Duration::ZERO), vec![lob.code.clone()], "an unpolled lobby is reaped");
        assert!(m.info(&lob.code).is_none(), "reaped lobby is gone");

        // A fresh Active match under a generous timeout is kept.
        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        m.join(&host.code, profile("Bob"), DeckIdentity::default(), deck(reg)).unwrap();
        assert!(m.reap_stale(Duration::from_secs(3600)).is_empty(), "fresh match kept");
        assert!(m.info(&host.code).is_some());

        // After a beat, a zero timeout sees both seats as vanished → reaped, and
        // the removed code is returned.
        std::thread::sleep(Duration::from_millis(2));
        let reaped = m.reap_stale(Duration::ZERO);
        assert_eq!(reaped, vec![host.code.clone()]);
        assert!(m.info(&host.code).is_none(), "reaped match is gone");

        // touch() resets liveness: a just-touched match survives a 1s-timeout reap.
        let h2 = m.create(profile("Cara"), DeckIdentity::default(), deck(reg)).unwrap();
        m.join(&h2.code, profile("Dan"), DeckIdentity::default(), deck(reg)).unwrap();
        std::thread::sleep(Duration::from_millis(2));
        m.touch(&h2.code, 0);
        m.touch(&h2.code, 1);
        assert!(m.reap_stale(Duration::from_secs(1)).is_empty(), "just-touched match kept");
    }

    /// A persisted match transcript on disk is reloaded into an Active, playable
    /// match when a new registry starts (restart recovery). Deletion on leave is
    /// also exercised.
    #[test]
    fn persisted_match_is_restored_on_startup() {
        let reg = leaked_catalog();
        let dir = std::env::temp_dir().join(format!("arcana-mm-{}-restore", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Hand-write a fresh (empty-transcript) persisted match.
        let pm = PersistedMatch {
            code: "RSTR".into(),
            commit: env!("ARCANA_COMMIT").into(),
            seed: 42,
            first: None,
            seats: vec![
                PersistedSeat { token: "tok0".into(), name: "Ada".into(),
                    identity: DeckIdentity::default(), deck: deck_names(reg, &deck(reg)) },
                PersistedSeat { token: "tok1".into(), name: "Ben".into(),
                    identity: DeckIdentity::default(), deck: deck_names(reg, &deck(reg)) },
            ],
            actions: Vec::new(),
            asks_order: true,
            auto_pass: Default::default(),
            stops: Default::default(),
        };
        std::fs::write(dir.join("RSTR.json"), serde_json::to_string(&pm).unwrap()).unwrap();

        // A new registry over that dir loads the match.
        let mut m = Matches::new(reg, 1, Some(dir.clone()));
        let info = m.info("RSTR").expect("restored match is present");
        assert_eq!(info.status, MatchStatus::Active);
        assert_eq!(info.seats[0].name, "Ada");
        assert_eq!(info.seats[1].name, "Ben");
        // Playable with the persisted tokens; wrong token is refused.
        let s = m.snapshot("RSTR", 0, "tok0").expect("restored game answers seat 0");
        assert_eq!(s.view.perspective, 0);
        assert!(m.snapshot("RSTR", 0, "wrong").is_err(), "token still enforced");

        // Leaving deletes the persisted file.
        m.leave("RSTR", 0, "tok0").unwrap();
        assert!(!dir.join("RSTR.json").exists(), "leave removes the persisted file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each seat's auto-pass level is its own and part of the transcript: the
    /// guest choosing full control leaves the host on the default, setting it
    /// re-persists, and a restored match comes back with both, so its next
    /// write still carries them. A transcript from before the field loads as
    /// the default for both seats; one from when the level was shared loads
    /// that level for both.
    #[test]
    fn each_seats_auto_pass_level_survives_a_restart() {
        let reg = leaked_catalog();
        let dir = std::env::temp_dir().join(format!("arcana-mm-{}-autopass", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = Matches::new(reg, 5, Some(dir.clone()));
        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        let guest = m.join(&host.code, profile("Bob"), DeckIdentity::default(), deck(reg)).unwrap();
        let path = dir.join(format!("{}.json", host.code));
        // A match thread replies before it writes, so wait for the write.
        let persisted_when = |done: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
            for _ in 0..500 {
                let read = std::fs::read_to_string(&path).ok()
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
                if let Some(v) = read.filter(|v| done(v)) { return v; }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the transcript at {} never reached the awaited state", path.display());
        };

        let levels = serde_json::json!(["default", "full_control"]);
        // The guest also sets stops of their own: every step of the host's
        // turn, none of the guest's.
        let mine = Stops::from_code("..........aaaaaaaaaa").unwrap();
        m.set_pass(&host.code, 1, &guest.token, AutoPass::FullControl, Some(mine)).unwrap();
        // The join wrote both seats' defaults; wait for this command's write.
        let joined = serde_json::json!(["default", "default"]);
        let before = persisted_when(&|v| v["auto_pass"] != joined);
        assert_eq!(before["auto_pass"], levels, "the guest's choice is the guest's alone");
        let stops = serde_json::json!([Stops::default().code(), mine.code()]);
        assert_eq!(before["stops"], stops, "so are the guest's stops");
        let n = before["actions"].as_array().unwrap().len();

        drop(m);
        let mut m = Matches::new(reg, 6, Some(dir.clone()));
        let creds = [(0, &host.token), (1, &guest.token)];
        let (seat, token) = creds.into_iter()
            .find(|(s, t)| !m.snapshot(&host.code, *s, t).unwrap().view.legal.is_empty())
            .expect("one seat is on the clock");
        m.action(&host.code, seat, token, 0).unwrap();
        let after = persisted_when(&|v| v["actions"].as_array().unwrap().len() > n);
        assert_eq!(after["auto_pass"], levels,
            "the restored match kept each seat's level and wrote them back");
        assert_eq!(after["stops"], stops, "and each seat's stops");
        let seat1 = m.snapshot(&host.code, 1, &guest.token).unwrap();
        assert_eq!(seat1.stops, mine.code(), "the guest's page is told its own stops");

        let old: PersistedMatch = serde_json::from_str(
            r#"{"code":"OLDT","seed":1,"seats":[],"actions":[]}"#).unwrap();
        assert_eq!(old.auto_pass, [PersistedAutoPass::Default; 2]);
        assert_eq!(old.stops.each_ref().map(|c| stops_of(c)), [Stops::default(); 2],
            "a transcript from before stops loads with the default stops");
        let shared: PersistedMatch = serde_json::from_str(
            r#"{"code":"SHRD","seed":1,"seats":[],"actions":[],"auto_pass":"full_control"}"#).unwrap();
        assert_eq!(shared.auto_pass, [PersistedAutoPass::FullControl; 2]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An open lobby is on disk from the moment it opens and comes back on
    /// startup under its code, with its host and deck, so a guest can join by
    /// the code the host shared and the host plays with the token it holds.
    /// The join replaces the lobby's file, so a second restart before any
    /// action restores the match, not the lobby.
    #[test]
    fn a_waiting_lobby_survives_a_restart() {
        let reg = leaked_catalog();
        let dir = std::env::temp_dir().join(format!("arcana-mm-{}-lobby", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = Matches::new(reg, 3, Some(dir.clone()));
        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();

        drop(m);
        let mut m = Matches::new(reg, 4, Some(dir.clone()));
        let info = m.info(&host.code).expect("the lobby is back under its code");
        assert_eq!(info.status, MatchStatus::Lobby);
        assert!(info.seats[0].filled && !info.seats[1].filled);
        assert_eq!(info.seats[0].name, "Alice");
        assert_eq!(m.by_code[&host.code].seats[0].deck, deck(reg), "the host's deck came back");

        let guest = m.join(&host.code, profile("Bob"), DeckIdentity::default(), deck(reg)).unwrap();
        let s0 = m.snapshot(&host.code, 0, &host.token).expect("the host's token plays seat 0");
        assert_eq!(s0.view.perspective, 0);

        drop(m);
        let mut m = Matches::new(reg, 5, Some(dir.clone()));
        assert_eq!(m.info(&host.code).unwrap().status, MatchStatus::Active,
            "a match joined but not yet played comes back as the match");
        let s1 = m.snapshot(&host.code, 1, &guest.token).expect("the guest's seat came back");
        assert_eq!(s1.view.perspective, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fresh directory for one test's match files.
    fn state_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("arcana-mm-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A two-seat transcript as JSON, each seat's deck given as `deck`.
    fn transcript(code: &str, deck: serde_json::Value, actions: serde_json::Value) -> String {
        let seat = |token: &str, name: &str| serde_json::json!({
            "token": token, "name": name, "identity": DeckIdentity::default(), "deck": deck,
        });
        serde_json::json!({
            "code": code, "commit": "0000000", "seed": 42,
            "seats": [seat("tok0", "Ada"), seat("tok1", "Ben")], "actions": actions,
        }).to_string()
    }

    /// Who takes the first turn of a duel is a fair coin flip off its seed: the
    /// one a solo game makes, over many seeds near half each, and in matches
    /// made as players make them both seats start. The file says which from
    /// the moment the guest joins, and each player's log says it once.
    #[test]
    fn either_player_can_go_first_and_both_are_told() {
        let host_first = (0..10_000u64).filter(|&s| crate::coin_flip(s) == 0).count();
        assert!((4_700..5_300).contains(&host_first), "the host goes first in {host_first} of 10000");

        let reg = leaked_catalog();
        let dir = state_dir("first");
        let mut m = Matches::new(reg, 9, Some(dir.clone()));
        let on_disk = |code: &str| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{code}.json"))).unwrap()).unwrap()
        };
        let mut started = [0; 2];
        for _ in 0..24 {
            let host = m.create(profile("Ada"), DeckIdentity::default(), deck(reg)).unwrap();
            assert_eq!(on_disk(&host.code).get("first"), None, "nobody is first in a lobby");
            let guest = m.join(&host.code, profile("Ben"), DeckIdentity::default(), deck(reg)).unwrap();
            // Before any move, or even a look.
            let file = on_disk(&host.code);
            assert_eq!(file["actions"], serde_json::json!([]));
            let first = file["first"].as_u64().expect("the file says who is first") as usize;
            started[first] += 1;
            for (seat, who) in [&host, &guest].into_iter().enumerate() {
                let s = m.snapshot(&host.code, seat as PlayerId, &who.token).unwrap();
                assert_eq!(s.view.active_player as usize, first);
                assert_eq!(s.events, [if seat == first { "You go first" } else { "Opponent goes first" }]);
                assert!(m.snapshot(&host.code, seat as PlayerId, &who.token).unwrap().events.is_empty(), "told once");
            }
            m.leave(&host.code, 0, &host.token).unwrap();
        }
        assert!(started.iter().all(|&n| n > 0), "over 24 matches each seat started {started:?} times");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plays a duel that `first` starts and returns it a step at a time: how
    /// many moves were made, and the position each seat then sees.
    fn played(reg: &'static CardRegistry, first: PlayerId) -> (Vec<Action>, Vec<(usize, [StateResponse; 2])>) {
        let mut core = GameCore::new_two_human(reg, 42, deck(reg), deck(reg), first);
        let mut steps = Vec::new();
        for _ in 0..160 {
            let at = [0, 1].map(|seat| position(core.snapshot_for(seat)));
            steps.push((core.record().actions.len(), at.clone()));
            let Some(seat) = core.awaiting_seat() else { break };
            let legal = &at[seat as usize].view.legal;
            let i = ["Keep", "Play ", "Cast ", "Attack with "].iter()
                .find_map(|w| legal.iter().position(|a| a.label.starts_with(w)))
                .or_else(|| legal.iter().position(|a| a.label != "Concede")).unwrap();
            core.apply_index_for(seat, i).unwrap();
        }
        (core.record().actions.clone(), steps)
    }

    /// What a seat is shown, without what it is told only once.
    fn position(mut s: StateResponse) -> StateResponse {
        (s.events, s.recent, s.seen) = Default::default();
        s
    }

    /// A match the guest started comes back from its file at the position it
    /// was left in, halfway through and at the end.
    #[test]
    fn a_match_the_guest_started_is_restored_to_the_same_position() {
        let reg = leaked_catalog();
        let (actions, steps) = played(reg, 1);
        assert_eq!(steps[0].1[0].view.active_player, 1);
        let (half, end) = (&steps[steps.len() / 2], steps.last().unwrap());
        assert!(half.1[0].view.turn >= 2 && end.1[0].view.turn > half.1[0].view.turn, "it got somewhere");
        for (what, (made, seen)) in [("halfway", half), ("at the end", end)] {
            let dir = state_dir(&format!("guest-first-{made}"));
            let mut file: serde_json::Value = serde_json::from_str(&transcript("GSTF",
                serde_json::json!(deck_names(reg, &deck(reg))), serde_json::json!(actions[..*made]))).unwrap();
            file["first"] = 1.into();
            std::fs::write(dir.join("GSTF.json"), file.to_string()).unwrap();
            let mut m = Matches::new(reg, 1, Some(dir.clone()));
            assert!(m.unrestored().is_empty(), "{what}: {:?}", m.unrestored());
            for (seat, token) in [(0, "tok0"), (1, "tok1")] {
                let back = m.snapshot("GSTF", seat, token).unwrap();
                assert!(back.events.is_empty(), "{what}: a restored match says nothing again: {:?}", back.events);
                assert!(position(back) == seen[seat as usize], "{what}, seat {seat}: another position");
            }
            // And it is still the guest's start once a move is written.
            let (seat, token) = if seen[0].view.legal.is_empty() { (1, "tok1") } else { (0, "tok0") };
            m.action("GSTF", seat, token, 0).unwrap();
            m.snapshot("GSTF", 0, "tok0").unwrap();
            let kept: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("GSTF.json")).unwrap()).unwrap();
            assert_eq!(kept["first"], 1, "{what}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A file from before the field was kept is a match the host started, and
    /// is restored to where it was. One that names no seat is refused.
    #[test]
    fn a_match_file_that_does_not_say_who_started_was_the_hosts() {
        let reg = leaked_catalog();
        let (actions, steps) = played(reg, 0);
        let (made, seen) = steps.last().unwrap();
        let dir = state_dir("no-first");
        let old = transcript("OLDF", serde_json::json!(deck_names(reg, &deck(reg))), serde_json::json!(actions[..*made]));
        assert!(!old.contains("\"first\""));
        std::fs::write(dir.join("OLDF.json"), &old).unwrap();
        let mut bad: serde_json::Value = serde_json::from_str(&old).unwrap();
        (bad["code"], bad["first"]) = ("BADF".into(), 2.into());
        std::fs::write(dir.join("BADF.json"), bad.to_string()).unwrap();
        // A match nobody had moved in shows whose turn it is at once.
        let fresh = transcript("NEWF", serde_json::json!(deck_names(reg, &deck(reg))), serde_json::json!([]));
        std::fs::write(dir.join("NEWF.json"), fresh).unwrap();
        let mut m = Matches::new(reg, 1, Some(dir.clone()));
        let lost = m.unrestored();
        assert_eq!(lost.iter().map(|u| u.code.as_str()).collect::<Vec<_>>(), ["BADF"], "{lost:?}");
        assert!(lost[0].why.contains("seat 2 went first"), "{}", lost[0].why);
        for (seat, token) in [(0, "tok0"), (1, "tok1")] {
            let back = m.snapshot("OLDF", seat, token).unwrap();
            assert!(position(back) == seen[seat as usize], "seat {seat}: another position");
            assert_eq!(m.snapshot("NEWF", seat, token).unwrap().view.active_player, 0);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A match's file names its cards and the build that wrote it. Card ids
    /// are a catalog's own numbering and move when cards are added, so a
    /// deck of ids restored by another build is a deck of other cards.
    #[test]
    fn a_match_is_stored_by_card_name_with_its_build() {
        let reg = leaked_catalog();
        let dir = state_dir("names");
        let mut m = Matches::new(reg, 3, Some(dir.clone()));
        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        m.join(&host.code, profile("Bob"), DeckIdentity::default(), deck(reg)).unwrap();

        let stored: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join(format!("{}.json", host.code))).unwrap()).unwrap();
        let names = deck_names(reg, &deck(reg));
        assert!(names.iter().all(|n| !n.is_empty()), "every card of the deck has a name");
        assert_eq!(stored["commit"], env!("ARCANA_COMMIT"));
        for seat in 0..2 {
            assert_eq!(stored["seats"][seat]["deck"], serde_json::json!(names),
                "seat {seat}'s deck is stored by name, in order");
        }

        drop(m);
        let m = Matches::new(reg, 4, Some(dir.clone()));
        for seat in 0..2 {
            assert_eq!(m.by_code[&host.code].seats[seat].deck, deck(reg),
                "seat {seat}'s deck came back as this build's cards");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What is not restored, each left out with a line in the log and none
    /// of them registered as a match: a transcript whose decks are card ids
    /// (written before decks were stored by name), one naming a card this
    /// catalog lacks, and one whose recorded actions the engine no longer
    /// accepts. The last used to come back as an active match with no game
    /// behind it.
    #[test]
    fn a_transcript_that_cannot_be_restored_is_not_a_match() {
        let reg = leaked_catalog();
        let dir = state_dir("refused");
        let names = serde_json::json!(deck_names(reg, &deck(reg)));
        let ids = serde_json::json!(deck(reg));
        let mut unknown = deck_names(reg, &deck(reg));
        unknown[0] = "No Such Card Was Ever Printed".into();
        // No resolution choice is pending when a game opens, so the engine
        // panics on this recorded action.
        let off_list = serde_json::json!([Action::SubmitResolutionChoice {
            id: 0, response: arcana_core::actions::ChoiceResponse::PayOrDecline { pay: true },
        }]);
        let none = serde_json::json!([]);
        std::fs::write(dir.join("GOOD.json"), transcript("GOOD", names.clone(), none.clone())).unwrap();
        std::fs::write(dir.join("BYID.json"), transcript("BYID", ids, none.clone())).unwrap();
        std::fs::write(dir.join("GONE.json"), transcript("GONE", serde_json::json!(unknown), none)).unwrap();
        std::fs::write(dir.join("DIVG.json"), transcript("DIVG", names, off_list)).unwrap();

        let mut m = Matches::new(reg, 1, Some(dir.clone()));
        assert_eq!(m.info("GOOD").map(|i| i.status), Some(MatchStatus::Active),
            "the control: the same file with names and no actions is restored");
        m.snapshot("GOOD", 0, "tok0").expect("and it answers");
        assert!(m.info("BYID").is_none(), "decks of card ids are not trusted");
        assert!(m.info("GONE").is_none(), "nor is a deck with a card this catalog lacks");
        assert!(m.info("DIVG").is_none(), "nor a transcript the engine no longer replays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A match whose file was written before the engine asked for the order of
    /// triggered abilities (CR 603.3b) is restored where it stood and goes
    /// on, and from then on its file has the answers it lacked. The same
    /// moves in a file that says they were asked for are not.
    #[test]
    fn a_match_file_from_before_triggers_were_ordered_is_restored() {
        let reg = leaked_catalog();
        let dir = state_dir("unordered");
        let (mut core, cards, old) = crate::tests::a_match_and_its_older_transcript(reg);
        let file = transcript("OLDT", serde_json::json!(deck_names(reg, &cards)), serde_json::json!(old));
        let mut claims: serde_json::Value = serde_json::from_str(&file).unwrap();
        assert!(claims.get("asks_order").is_none(), "an older file has no such field");
        claims["asks_order"] = true.into();
        claims["code"] = "ASKS".into();
        std::fs::write(dir.join("OLDT.json"), &file).unwrap();
        std::fs::write(dir.join("ASKS.json"), claims.to_string()).unwrap();

        let mut m = Matches::new(reg, 1, Some(dir.clone()));
        assert!(m.info("ASKS").is_none(), "it lacks the answers it says it has");
        assert_eq!(m.info("OLDT").map(|i| i.status), Some(MatchStatus::Active));
        let tokens = ["tok0", "tok1"];
        let labels = |s: StateResponse| s.view.legal.into_iter().map(|l| l.label).collect::<Vec<_>>();
        let [here, there] = [0, 1].map(|p| (labels(core.snapshot_for(p)), labels(m.snapshot("OLDT", p, tokens[p as usize]).unwrap())));
        assert_eq!(here.0, here.1, "the same position, for the host");
        assert_eq!(there.0, there.1, "and for the guest");
        let new = core.record().actions.clone();
        assert!(new.len() > old.len());

        let seat = u8::from(here.0.is_empty());
        m.action("OLDT", seat, tokens[seat as usize], 0).unwrap();
        // A match thread replies before it writes, so wait for the write.
        let written = (0..500).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            let pm: PersistedMatch = serde_json::from_str(&std::fs::read_to_string(dir.join("OLDT.json")).ok()?).ok()?;
            pm.asks_order.then_some(pm)
        }).expect("the match is written again");
        assert!(written.actions.len() > new.len() && written.actions[..new.len()] == new[..], "with the answers it lacked");
        drop(m);
        let mut m = Matches::new(reg, 2, Some(dir.clone()));
        m.snapshot("OLDT", 0, "tok0").expect("and is restored from that");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A match whose recorded moves this engine does not allow is not taken
    /// up again: the engine would apply them all the same, and the players
    /// would go on in another game. The server says which match, at which
    /// move, and by which build it was written. The file stays as it was
    /// and its code is not given to a new match, which would write over it.
    #[test]
    fn a_match_that_no_longer_goes_as_played_is_kept_and_named() {
        let reg = leaked_catalog();
        let dir = state_dir("kept");
        let mut m = Matches::new(reg, 11, Some(dir.clone()));
        let host = m.create(profile("Ada"), DeckIdentity::default(), deck(reg)).unwrap();
        let guest = m.join(&host.code, profile("Ben"), DeckIdentity::default(), deck(reg)).unwrap();
        let code = host.code.clone();
        // Play up to a land, with another land still in that hand.
        let creds = [&host.token, &guest.token];
        let mut spare = None;
        for _ in 0..200 {
            let (seat, s) = [0u8, 1].into_iter().map(|p| (p, m.snapshot(&code, p, creds[p as usize]).unwrap()))
                .find(|(_, s)| !s.view.legal.is_empty()).expect("someone is choosing");
            let at = |l: &str| s.view.legal.iter().position(|a| a.label.starts_with(l));
            let i = at("Keep").or_else(|| at("Play ")).or_else(|| at("Pass")).unwrap_or(0);
            let played = s.view.legal[i].source;
            m.action(&code, seat, creds[seat as usize], i).unwrap();
            if s.view.legal[i].label.starts_with("Play ") {
                spare = s.view.players[seat as usize].hand.iter().find(|c| c.is_land && Some(c.id) != played).map(|c| c.id);
                if spare.is_some() { break; }
            }
        }
        let spare = spare.expect("a second land in hand");
        let path = dir.join(format!("{code}.json"));
        // A match thread replies before it writes: wait for the land.
        let lands = |v: &serde_json::Value| v["actions"].as_array().unwrap().iter().rposition(|a| a.get("PlayLand").is_some());
        let whole = (0..500).find_map(|_| {
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            if lands(&v).is_none() { std::thread::sleep(Duration::from_millis(10)); }
            lands(&v).is_some().then_some(v)
        }).expect("the land was written");
        drop(m);
        let (all, land) = (whole["actions"].as_array().unwrap().len(), lands(&whole).unwrap());

        let store = |v: &serde_json::Value| { let text = v.to_string(); std::fs::write(&path, &text).unwrap(); text };
        // The same match with a second land that turn, with the turn's first
        // land played before anyone kept a hand, and with moves after a
        // concession; and as it was.
        let play = |object_id: ObjectId| serde_json::to_value(Action::PlayLand { object_id, mdfc_back: false }).unwrap();
        let with = |at: usize, moves: Vec<serde_json::Value>| {
            let mut v = whole.clone();
            v["actions"].as_array_mut().unwrap().splice(at..at, moves);
            v
        };
        let [concede, pass] = [Action::Concede, Action::PassPriority].map(|a| serde_json::to_value(a).unwrap());
        for (v, why) in [
            (with(land + 1, vec![play(spare)]), format!("move {} of {} is not legal in this version", land + 2, all + 1)),
            (with(0, vec![play(spare)]), format!("move 1 of {} is not legal in this version", all + 1)),
            (with(all, vec![concede, pass]), format!("the game is over after move {} of {}", all + 1, all + 2)),
        ] {
            let text = store(&v);
            // The seed's first code is this match's own, so an unguarded
            // registry would hand it out next.
            let mut m = Matches::new(reg, 11, Some(dir.clone()));
            assert!(m.info(&code).is_none(), "{why}: not a match");
            let kept = m.unrestored();
            assert_eq!(kept.len(), 1, "{why}");
            assert_eq!((&kept[0].code, &kept[0].players[..], &kept[0].file), (&code, &["Ada".to_string(), "Ben".to_string()][..], &path));
            assert_eq!(kept[0].why, format!("{why} (written by this build)"));
            // A player who comes back, or joins, or leaves, is told so.
            let told = m.absent(&code);
            assert!(told.contains("could not restore this match"), "{told}");
            assert_eq!(m.route(&code, 0, &host.token).err(), Some(told.clone()));
            assert_eq!(m.join(&code, profile("Cy"), DeckIdentity::default(), deck(reg)).err(), Some(told.clone()));
            assert_eq!(m.leave(&code, 0, &host.token).err(), Some(told));
            let next = m.create(profile("Dee"), DeckIdentity::default(), deck(reg)).unwrap();
            assert_ne!(next.code, code, "the code is taken while the file is there");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "the file is as it was");
            m.leave(&next.code, 0, &next.token).unwrap();
        }
        store(&whole);
        let mut m = Matches::new(reg, 11, Some(dir.clone()));
        assert_eq!(m.info(&code).map(|i| i.status), Some(MatchStatus::Active), "the control: as it was played");
        assert!(m.unrestored().is_empty());
        assert_eq!(m.absent("ZZZZ"), "no match with that code");

        // A file nobody can read keeps its name's code too.
        drop(m);
        std::fs::write(&path, "{ torn").unwrap();
        let mut m = Matches::new(reg, 11, Some(dir.clone()));
        let kept = m.unrestored();
        assert!(kept[0].code == code && kept[0].players.is_empty() && kept[0].why.starts_with("its file is not a match"), "{kept:?}");
        assert_ne!(m.create(profile("Dee"), DeckIdentity::default(), deck(reg)).unwrap().code, code);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ torn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A lobby that closes, whether cancelled by its host, reaped once the
    /// host stops polling, or evicted by the registry's bound, takes its file
    /// with it: a restart brings back exactly the lobbies still open.
    #[test]
    fn closed_lobbies_are_not_restored() {
        let reg = leaked_catalog();
        let dir = std::env::temp_dir().join(format!("arcana-mm-{}-closed", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = Matches::new(reg, 8, Some(dir.clone()));
        let d = deck(reg);
        let cancelled = m.create(profile("A"), DeckIdentity::default(), d.clone()).unwrap();
        m.leave(&cancelled.code, 0, &cancelled.token).unwrap();
        let reaped = m.create(profile("B"), DeckIdentity::default(), d.clone()).unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(m.reap_stale(Duration::ZERO), vec![reaped.code]);
        for _ in 0..200 {
            m.create(profile("C"), DeckIdentity::default(), d.clone()).unwrap();
        }
        let mut open: Vec<String> = m.by_code.keys().cloned().collect();

        drop(m);
        let m = Matches::new(reg, 9, Some(dir.clone()));
        let mut restored: Vec<String> = m.by_code.keys().cloned().collect();
        open.sort();
        restored.sort();
        assert_eq!(restored, open, "the open lobbies come back, and no other");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bad join codes, a full match, and a second start are all rejected.
    #[test]
    fn join_failures_are_reported() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 999, None);
        assert!(m.join("ZZZZ", profile("x"), DeckIdentity::default(), deck(reg)).is_err());

        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        m.join(&host.code, profile("Bob"), DeckIdentity::default(), deck(reg)).unwrap();
        // Now full / already started.
        let third = m.join(&host.code, profile("Eve"), DeckIdentity::default(), deck(reg));
        assert!(third.is_err(), "a started match can't be joined again");

        // An empty deck is refused on both create and join.
        assert!(m.create(profile("x"), DeckIdentity::default(), Vec::new()).is_err());

        // W-2 regression: an unregistered card id is refused at create AND join
        // (previously it panicked the spawned match thread — silent match death).
        let mut poisoned = deck(reg);
        poisoned[0] = u32::MAX;
        let err = m.create(profile("x"), DeckIdentity::default(), poisoned.clone()).unwrap_err();
        assert!(err.contains("unknown card id"), "got: {err}");
        let host2 = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        let err = m.join(&host2.code, profile("Mallory"), DeckIdentity::default(), poisoned)
            .unwrap_err();
        assert!(err.contains("unknown card id"), "got: {err}");
        // A lobby the poisoned join bounced off is still joinable.
        assert!(m.join(&host2.code, profile("Bob"), DeckIdentity::default(), deck(reg)).is_ok());

        // Oversized decks are capped.
        let card = deck(reg)[0];
        let err = m.create(profile("x"), DeckIdentity::default(),
            vec![card; crate::MAX_DECK_SIZE + 1]).unwrap_err();
        assert!(err.contains("at most"), "got: {err}");
    }

    /// A client must present the right token for its seat, and can't act as the
    /// other seat or out of turn.
    #[test]
    fn token_and_turn_are_enforced() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 7, None);
        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        let guest = m.join(&host.code, profile("Bob"), DeckIdentity::default(), deck(reg)).unwrap();

        // Wrong token for seat 0 → unauthorized.
        assert!(m.snapshot(&host.code, 0, "deadbeef").is_err());
        // Using the guest's token to act as seat 0 → unauthorized.
        assert!(m.action(&host.code, 0, &guest.token, 0).is_err());

        // Find who's to act and confirm the other seat is refused (out of turn).
        let s0 = m.snapshot(&host.code, 0, &host.token).unwrap();
        let (actor, actor_tok, waiter, waiter_tok) = if s0.view.legal.is_empty() {
            (1, &guest.token, 0, &host.token)
        } else {
            (0, &host.token, 1, &guest.token)
        };
        assert!(m.action(&host.code, waiter, waiter_tok, 0).is_err(),
            "the off-turn seat can't act");
        assert!(m.action(&host.code, actor, actor_tok, 0).is_ok(),
            "the on-turn seat can act");
    }

    /// Leaving/cancelling removes the match and requires the seat's own token.
    #[test]
    fn leave_removes_the_match_and_checks_token() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 1, None);
        let host = m.create(profile("Alice"), DeckIdentity::default(), deck(reg)).unwrap();
        assert!(m.leave(&host.code, 0, "wrongtoken").is_err(), "wrong token can't cancel");
        assert!(m.info(&host.code).is_some(), "still there after a bad cancel");
        assert!(m.leave(&host.code, 0, &host.token).is_ok(), "host cancels its lobby");
        assert!(m.info(&host.code).is_none(), "cancelled match is gone");
    }

    /// The registry is bounded: past [`MAX_MATCHES`], a new lobby takes the
    /// place of the oldest one nobody joined.
    #[test]
    fn idle_lobbies_are_pruned_to_a_bound() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 2, None);
        let d = deck(reg);
        let first = m.create(profile("A"), DeckIdentity::default(), d.clone()).unwrap();
        let mut last = first.clone();
        for _ in 0..200 {
            last = m.create(profile("A"), DeckIdentity::default(), d.clone()).unwrap();
        }
        assert_eq!(m.by_code.len(), MAX_MATCHES, "idle lobbies pruned to the bound");
        assert!(m.info(&first.code).is_none(), "the oldest lobby gave way");
        assert!(m.info(&last.code).is_some(), "the newest is there");
    }

    /// When every place is a game being played there is no room for a lobby,
    /// and none of the games is dropped to make some.
    #[test]
    fn a_full_server_refuses_a_lobby_and_drops_no_game() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 3, None);
        let d = deck(reg);
        let mut playing = Vec::new();
        for _ in 0..MAX_MATCHES {
            let host = m.create(profile("H"), DeckIdentity::default(), d.clone()).unwrap();
            m.join(&host.code, profile("G"), DeckIdentity::default(), d.clone()).unwrap();
            playing.push(host);
        }
        let refused = m.create_from(None, profile("Late"), DeckIdentity::default(), d.clone()).unwrap_err();
        assert!(refused.limit && refused.why.contains("the server is full"), "{refused:?}");
        assert_eq!(m.by_code.len(), MAX_MATCHES);
        for host in &playing {
            assert!(m.snapshot(&host.code, 0, &host.token).is_ok(), "match {} is still being played", host.code);
        }
        // A place opens when a game ends, by a player leaving or by its last move.
        m.leave(&playing[0].code, 0, &playing[0].token).unwrap();
        let late = m.create(profile("Late"), DeckIdentity::default(), d.clone()).unwrap();
        m.join(&late.code, profile("G"), DeckIdentity::default(), d.clone()).unwrap();
        assert!(m.create(profile("Later"), DeckIdentity::default(), d.clone()).is_err());
        m.mark_over(&playing[1].code);
        m.create(profile("Later"), DeckIdentity::default(), d).unwrap();
        assert_eq!(m.by_code.len(), MAX_MATCHES);
    }

    /// One address on the network holds seats in [`MAX_MATCHES_PER_ADDRESS`]
    /// matches and no more, by hosting or by joining; another address, and
    /// the machine itself, are not held to what it took.
    #[test]
    fn one_address_holds_a_few_matches_and_no_more() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 4, None);
        let d = deck(reg);
        let guest: Option<IpAddr> = Some([192, 168, 1, 20].into());
        let other: Option<IpAddr> = Some([192, 168, 1, 21].into());
        let local: Option<IpAddr> = Some([127, 0, 0, 1].into());
        let create = |m: &mut Matches, from| m.create_from(from, profile("P"), DeckIdentity::default(), d.clone());
        let mut held = Vec::new();
        for _ in 0..MAX_MATCHES_PER_ADDRESS {
            held.push(create(&mut m, guest).unwrap());
        }
        let refused = create(&mut m, guest).unwrap_err();
        assert!(refused.limit && refused.why.contains("this address already has a seat in 4 matches"), "{refused:?}");
        // Nor a seat in someone else's lobby; its own lobby it may join.
        let theirs = create(&mut m, other).unwrap();
        let refused = m.join_from(guest, &theirs.code, profile("P"), DeckIdentity::default(), d.clone()).unwrap_err();
        assert!(refused.limit, "{refused:?}");
        assert_eq!(m.info(&theirs.code).unwrap().status, MatchStatus::Lobby, "the refused join left the lobby open");
        m.join_from(guest, &held[0].code, profile("P"), DeckIdentity::default(), d.clone()).unwrap();
        // The machine the server runs on is not counted.
        for _ in 0..MAX_MATCHES_PER_ADDRESS + 1 {
            create(&mut m, local).unwrap();
        }
        // A match left, or one that ended, gives its place back.
        m.leave(&held[1].code, 0, &held[1].token).unwrap();
        m.join_from(guest, &theirs.code, profile("P"), DeckIdentity::default(), d.clone()).unwrap();
        assert!(create(&mut m, guest).is_err());
        m.mark_over(&held[0].code);
        create(&mut m, guest).unwrap();
    }

    /// A name longer than [`MAX_NAME_CHARS`] is refused, at create and at
    /// join, and one of exactly that many characters is kept whole.
    #[test]
    fn names_are_held_to_a_length() {
        let reg = leaked_catalog();
        let mut m = Matches::new(reg, 5, None);
        let d = deck(reg);
        let long = "é".repeat(MAX_NAME_CHARS + 1);
        let fits = "é".repeat(MAX_NAME_CHARS);
        let named = |name: &str, archetype: &str| DeckIdentity {
            name: name.to_string(), archetype: archetype.to_string(), ..DeckIdentity::default()
        };
        let host = m.create(profile(&fits), named(&fits, &fits), d.clone()).unwrap();
        assert_eq!(m.info(&host.code).unwrap().seats[0].name, fits);
        for (who, identity, what) in [
            (long.as_str(), named("d", "aggro"), "a player's name"),
            ("p", named(&long, "aggro"), "a deck's name"),
            ("p", named("d", &long), "a deck's archetype"),
        ] {
            let want = format!("{what} may have at most 80 characters; got 81");
            assert_eq!(m.create(profile(who), identity.clone(), d.clone()).unwrap_err(), want);
            assert_eq!(m.join(&host.code, profile(who), identity, d.clone()).unwrap_err(), want);
        }
        assert_eq!(m.info(&host.code).unwrap().status, MatchStatus::Lobby);
    }
}
