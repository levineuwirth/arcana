// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! `arcana-web` — an MVP web/server GUI for playing a game of Arcana against a
//! bot in the browser. The first step toward an MTGA/MTGO-style frontend.
//!
//! All game logic lives in the library crate ([`arcana_web`]); this binary is
//! just the axum/tokio HTTP shell around it:
//!
//! * `GET  /`       → the single-page game UI (`static/index.html`, embedded).
//! * `GET  /deck`   → the deckbuilder UI (`static/deck.html`, embedded).
//! * `GET  /theme.css` → the shared design-token stylesheet (themes, mana palette).
//! * `GET  /app.js` → the shared frontend module (card component, theme, Api).
//! * `GET  /assets/…` → the vendored fonts, the Mana symbol font and stylesheet,
//!   and their licences ([`arcana_web::assets`], embedded).
//! * `GET  /glossary`→ keyword reminder text (base name → reminder), static.
//! * `GET  /state`  → advance through bot/trivial decisions, return the human's
//!   [`ViewState`](arcana_core::view::ViewState) + the opponent action log.
//! * `POST /action` → body `{ "index": N }`, apply `legal[N]`, advance, return
//!   the new state. Out-of-range `N` → 400.
//! * `POST /combat` → body `{ "kind":"attackers", "attackers":[…] }` or
//!   `{ "kind":"blockers", "blockers":[…] }`, the incremental combat builder's
//!   declaration; checked against the rules. Illegal set → 400.
//! * `POST /autotap`→ body `{ "object_id": N }`, MTGA-style "click to play":
//!   auto-tap mana for hand card N and cast/play it, or answer with the ways
//!   to if a choice remains. With `keep` (permanents to leave untapped) or
//!   `with` (exactly what to tap or exile for convoke, improvise or delve) it
//!   only answers with the ways. Not playable → 400.
//! * `POST /play`   → body `{ "plan": [Action, …] }`, a play from `/suggest`
//!   or a way from `/autotap` (its mana abilities, then its cast), checked
//!   against the rules. A stale plan → 400, and nothing is applied.
//! * `POST /bottom` → body `{ "ids": [N, …] }`, the London-mulligan bottoming:
//!   put the chosen cards on the bottom of the library. Malformed → 400.
//! * `POST /search` → body `{ q, colors, lands, limit }`, the deckbuilder's card
//!   search (`cardsearch`): `q` is a line in Scryfall's syntax, `colors` the
//!   color buttons that are down, `lands` the land button. Returns
//!   `{ cards: [CardInfo, …], total }`, the cards capped at 200; a line that
//!   cannot be read → 400 with the reason.
//! * `GET  /formats`→ built-in `[FormatSpec]` for the legality selector.
//! * `POST /import` → body `{ "text": "<deck list>" }`, parse Arena/MTGO format →
//!   resolved `ImportedDeck` (main/sideboard CardInfos + unresolved names).
//! * `POST /export` → body `{ name, main, sideboard }`, cards as `[name, count]` → `{ text }`, the deck as a
//!   list `/import` reads back the same. The pages write no deck text of their own.
//! * `POST /legality`→ body `{ main, sideboard, spec }` → `LegalityReport`.
//! * `GET  /sample-deck` → the baseline sample deck as `[CardId]` (opponent picker).
//! * `GET  /library` → the deck library's page; `GET /library/store` → its
//!   lists (`group`, `q`, `colors`, `all`, `offset`, `limit`), `GET
//!   /library/store/deck?id=…` → one in full, `GET /library/store/random` →
//!   one that is ready to play, of `group` or of any. Host only: the lists
//!   are files on the host's disk ([`arcana_web::library`]).
//! * `GET  /games` → the finished solo games, and a viewer for one.
//! * `GET  /games/store` → their summaries, newest first; `GET` or `DELETE
//!   /games/store/{id}` → one whole game, or its removal; `GET
//!   /games/store/{id}/review` → its choices scored, or how far the scoring
//!   is; `GET /games/store/{id}/review/opponent` → the same for the other
//!   seat's choices, which are scored only once a `POST` there has asked;
//!   `POST /games/store/{id}/play-on` → the solo game becomes this one,
//!   taken up before a move. Host only: a saved
//!   game holds both hands ([`arcana_web::savedgame`]).
//! * `POST /new`    → optional `{ seed, deck, opponent }`; human plays `deck`, bot
//!   plays `opponent` (mirrors `deck` if absent). Invalid decks fall back to sample.
//!
//! ## Concurrency / lifetime note
//! `Session<'a>` borrows the `CardRegistry`, and `Seat::Bot(Box<dyn StatePolicy>)`
//! is `!Send`, so the live game can't be shared directly in axum's
//! `Send + Sync` router state. Instead a single dedicated worker thread OWNS the
//! [`GameCore`] (building and leaking the registry to `'static` locally, as the
//! single-process design calls for) and the async handlers talk to it over
//! channels — only plain-data [`StateResponse`]s and command messages cross
//! threads. This keeps all game state on one thread (no locking races) and
//! satisfies the framework's bounds without touching the engine crates.
//! The catalog itself is read-only and `Sync`: what is asked of it alone (a
//! search, an import, a deck's legality) is answered beside the game
//! ([`ask_catalog`]).
//!
//! ## Who can reach what
//! On a LAN bind (`HOST=0.0.0.0`) the routes under [`guard_local_only`] answer
//! the host machine only; every other route answers anyone on the network.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arcana_web::cardsearch::CardSearch;
use arcana_core::deck::{check_legality, builtin_formats, deck_text, FormatSpec};
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::types::{CardId, PlayerId};
use arcana_ai::session::{AutoPass, PassUntil, Stops};
use arcana_web::matchmaking::Matches;
use arcana_web::review::{Look, Reviewer, Whose};
use arcana_web::savedgame::GameStore;
use arcana_web::{
    deck_identity_view, personalities, resolve_import, CombatSubmission, DeckIdentity,
    GameCore, MatchConfig, PayWish, PlayerProfile,
    StateResponse, Suggestion,
};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot};

/// The single-page UI, embedded so the binary is self-contained.
const INDEX_HTML: &str = include_str!("../static/index.html");
const HUB_HTML: &str = include_str!("../static/hub.html");
const DECKS_HTML: &str = include_str!("../static/decks.html");
/// The finished games, and a viewer that steps through one.
const GAMES_HTML: &str = include_str!("../static/games.html");
const ANALYSIS_HTML: &str = include_str!("../static/analysis.html");
/// The deckbuilder page (browse the catalog, build a deck, play it).
const DECK_HTML: &str = include_str!("../static/deck.html");
/// Shared design-token stylesheet (themes, type, mana palette, card component).
const THEME_CSS: &str = include_str!("../static/theme.css");
/// Shared frontend module (theme switcher, card component, zoom, Api client).
const APP_JS: &str = include_str!("../static/app.js");

/// A request to the game worker thread. Each carries a oneshot reply channel.
enum Command {
    State(oneshot::Sender<StateResponse>),
    Action { index: usize, reply: oneshot::Sender<Result<StateResponse, String>> },
    Combat { sub: CombatSubmission, reply: oneshot::Sender<Result<StateResponse, String>> },
    AutoTap { target: ObjectId, wish: Option<PayWish>, reply: oneshot::Sender<Result<StateResponse, String>> },
    Play { plan: Vec<arcana_core::actions::Action>, reply: oneshot::Sender<Result<StateResponse, String>> },
    Activate { source: ObjectId, keep: Option<Vec<ObjectId>>, reply: oneshot::Sender<Result<StateResponse, String>> },
    SetAutoPass { level: AutoPass, stops: Option<Stops>, reply: oneshot::Sender<StateResponse> },
    PassUntil { target: PassUntil, reply: oneshot::Sender<StateResponse> },
    Bottom { ids: Vec<ObjectId>, reply: oneshot::Sender<Result<StateResponse, String>> },
    Suggest { deep: bool, reply: oneshot::Sender<Vec<Suggestion>> },
    /// Replace the solo game with a saved one, taken up before its move `upto`.
    PlayOn {
        summary: Box<arcana_web::savedgame::Summary>,
        game: Box<arcana_web::savedgame::SavedGame>,
        upto: usize,
        reply: oneshot::Sender<Result<StateResponse, String>>,
    },
    New {
        seed: Option<u64>,
        deck: Option<Vec<CardId>>,
        opponent: Option<Vec<CardId>>,
        config: Option<MatchConfig>,
        reply: oneshot::Sender<Result<StateResponse, String>>,
    },
}

/// Identifies a seat in a networked match: the join code, the seat index, and
/// the secret token that authorizes acting as that seat. Extracted from query
/// params on every `/m/*` request.
#[derive(Debug, Clone, Deserialize)]
struct MatchRef {
    code: String,
    seat: PlayerId,
    token: String,
}

/// Shared server state. Cheap to clone, `Send + Sync + 'static` as axum requires.
///
/// The SOLO game lives behind `tx` (its own worker thread). NETWORKED matches
/// live in `matches` — each Active match has its OWN game thread, so heavy work
/// in one never blocks another or the solo game. Lobby ops + auth run inline in
/// the async handlers under the `matches` lock (no game work held); play ops
/// route to the per-match thread and await after releasing the lock.
#[derive(Clone)]
struct AppState {
    tx: mpsc::UnboundedSender<Command>,
    art: Arc<ArtCache>,
    /// Broadcasts the join code of any networked match whose state just changed,
    /// so each open `/m/ws` task can push the fresh per-seat view to its client
    /// (server push instead of polling). The payload is just the code; the task
    /// re-fetches its own projection.
    changes: broadcast::Sender<String>,
    /// Networked-match registry/coordinator (per-match game threads behind it).
    matches: Arc<std::sync::Mutex<Matches>>,
    /// Per-profile deck-store persistence (Phase 2.2) — plain fs reads/writes,
    /// no interior state, so it needs no lock.
    decks: Arc<arcana_web::deckstore::DeckStore>,
    /// Finished solo games on disk. The solo worker writes them, the `/games`
    /// routes read and delete them; every write is a whole-file rename.
    games: Arc<GameStore>,
    /// The thread that scores them.
    reviewer: Arc<Reviewer>,
    /// Deck lists to play with and against, read from a folder.
    library: Arc<arcana_web::library::Library>,
    /// What each kept game says of its two decks, read once a file.
    rows: Arc<arcana_web::deckrecord::RowCache>,
    reg: &'static CardRegistry,
    /// Leave to work on a question about the catalog, for [`ask_catalog`].
    asking: Arc<tokio::sync::Semaphore>,
    /// The sockets each seat of a duel has open, held to [`SEAT_SOCKETS`].
    sockets: Arc<PerSeat>,
    /// The suggestions each seat of a duel is waiting for, held to
    /// [`SEAT_SUGGESTIONS`].
    suggesting: Arc<PerSeat>,
    /// Leave to work out a duel's suggestions, [`SUGGESTIONS_AT_ONCE`] of them.
    thinking: Arc<tokio::sync::Semaphore>,
    /// How often a duel's socket asks its client whether it is still there:
    /// [`SOCKET_KEEPALIVE`], or less in a test.
    socket_keepalive: std::time::Duration,
}

/// How often a duel's socket pings its client and marks the seat seen. A
/// client that has sent nothing between two of these, not even the answer to
/// the ping, is gone without having said so (its network dropped): the socket
/// is closed, which gives back its place among the seat's [`SEAT_SOCKETS`]
/// and lets the seat go stale. Twenty seconds is a third of the default
/// `MATCH_TIMEOUT_SECS`, so a seat with a live socket is never near it.
const SOCKET_KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(20);

/// The most sockets one seat of a duel has open at once. Each is a task that
/// asks the match for the seat's view whenever the match changes. A player
/// needs one; four leaves room for a second tab and for a socket being
/// replaced while the old one closes.
const SEAT_SOCKETS: usize = 4;

/// The most a socket's client may send in one message. The client sends
/// nothing but the protocol's own control frames (125 bytes at most), and
/// what it does send is read and dropped; without this a message of 64 MiB
/// would be buffered first.
const SOCKET_MESSAGE_BYTES: usize = 1024;

/// The most suggestions one seat of a duel may be waiting for at once. The
/// play screen asks for one per decision, and the game cannot move on until
/// the match's thread has answered it, so two is one more than a page needs;
/// a third is refused, and the other seat's move waits behind two at most.
const SEAT_SUGGESTIONS: usize = 2;

/// How many duels have their suggestions worked out at once; the rest wait
/// their turn. Each is a search that keeps a core busy, a `deep` one for
/// about four times as long. Two of them leave cores for the games being
/// played and for the solo game, as [`CATALOG_QUESTIONS_AT_ONCE`] does.
const SUGGESTIONS_AT_ONCE: usize = 2;

/// The largest body `/lobby/*` and `/m/*` read. The longest a page sends is a
/// lobby's: a deck of [`arcana_web::MAX_DECK_SIZE`] card ids and three short
/// names, under 5 KiB. This leaves room for more than ten times that, where
/// the default would read 2 MiB.
const DUEL_BODY_BYTES: usize = 64 * 1024;

/// A count per seat of a duel, with a most.
#[derive(Default)]
struct PerSeat(std::sync::Mutex<std::collections::HashMap<(String, PlayerId), usize>>);

/// One of a seat's [`PerSeat`] places, given back when dropped.
struct SeatPlace {
    of: Arc<PerSeat>,
    seat: (String, PlayerId),
}

impl PerSeat {
    /// A place for the seat, unless it already has `most`.
    fn take(self: &Arc<Self>, code: &str, seat: PlayerId, most: usize) -> Option<SeatPlace> {
        let key = (code.to_string(), seat);
        let mut held = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = held.entry(key.clone()).or_insert(0);
        if *n >= most {
            return None;
        }
        *n += 1;
        Some(SeatPlace { of: self.clone(), seat: key })
    }
}

impl Drop for SeatPlace {
    fn drop(&mut self) {
        let mut held = self.of.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(n) = held.get_mut(&self.seat) {
            *n -= 1;
            if *n == 0 {
                held.remove(&self.seat);
            }
        }
    }
}

/// A sound request that a limit was in the way of: 429, with the reason.
fn too_many(msg: impl Into<String>) -> Response {
    (StatusCode::TOO_MANY_REQUESTS, err(msg)).into_response()
}

/// How many questions about the catalog are worked on at once. Anyone on the
/// network can ask them, and one can read every card, so the rest wait their
/// turn: they leave cores for the games, and threads for the saved games and
/// the library, which are read on the same pool.
const CATALOG_QUESTIONS_AT_ONCE: usize = 2;

/// Card-art proxy with a persistent on-disk cache. The browser requests
/// `/art?name=…` from us instead of hammering Scryfall's rate-limited API
/// directly (which fails progressively as you browse). We serve a cached image
/// instantly, or fetch it from Scryfall ONCE — throttled to a polite cadence —
/// and cache it to disk so it persists across sessions (and works offline after).
struct ArtCache {
    dir: PathBuf,
    client: reqwest::Client,
    /// Serializes outbound Scryfall API fetches to a minimum spacing (their API
    /// asks for ~50–100ms between requests). Only the API-resolve fallback path
    /// uses this; cache hits and CDN downloads (from the bulk map) don't.
    gate: tokio::sync::Mutex<Instant>,
    /// Lowercased card name → Scryfall CDN image URL, from the one-time bulk-data
    /// download. The CDN is NOT rate-limited, so once this is loaded we resolve
    /// every card from it and can download images in parallel (no API, no
    /// throttle). `None` until loaded.
    bulk: tokio::sync::RwLock<Option<std::collections::HashMap<String, ArtUrls>>>,
    /// Progress of a "download all art" background job (one at a time).
    warm: WarmState,
}

/// Minimal projection of a Scryfall bulk-data card object: just name + image URL
/// (single-faced `image_uris`, or the first face's for DFCs). Unknown fields are
/// ignored, so we don't pull the ~80 other fields per card into memory.
#[derive(Deserialize)]
struct BulkCard {
    name: String,
    #[serde(default)]
    image_uris: Option<BulkImg>,
    #[serde(default)]
    card_faces: Option<Vec<BulkFace>>,
}
#[derive(Deserialize)]
struct BulkImg {
    #[serde(default)]
    normal: Option<String>,
    #[serde(default)]
    large: Option<String>,
    /// The illustration only (no frame/title) — Scryfall's `art_crop`.
    #[serde(default)]
    art_crop: Option<String>,
}
#[derive(Deserialize)]
struct BulkFace {
    #[serde(default)]
    image_uris: Option<BulkImg>,
}

/// Resolved CDN URLs for a card: the full card image and the art crop
/// (illustration only). Either may be missing.
#[derive(Clone, Default)]
struct ArtUrls {
    full: Option<String>,
    art: Option<String>,
}
impl ArtUrls {
    fn is_empty(&self) -> bool { self.full.is_none() && self.art.is_none() }
    /// The URL for a variant ("art" → art crop; anything else → full card).
    fn for_variant(&self, variant: &str) -> Option<String> {
        if variant == "art" { self.art.clone() } else { self.full.clone() }
    }
}

impl BulkCard {
    fn best_urls(self) -> ArtUrls {
        // Single-faced image_uris, else the first face's (DFCs).
        let img = self.image_uris.or_else(||
            self.card_faces.into_iter().flatten().find_map(|f| f.image_uris));
        match img {
            Some(i) => ArtUrls { full: i.normal.or(i.large), art: i.art_crop },
            None => ArtUrls::default(),
        }
    }
}

/// The `oracle_cards` download in Scryfall's `/bulk-data` index. Scryfall
/// serves the dump only as gzipped JSONL, under `jsonl_download_uri`; the
/// plain-array `download_uri` is gone.
fn oracle_cards_jsonl_uri(idx: &serde_json::Value) -> Option<String> {
    idx.get("data")?.as_array()?.iter()
        .find(|o| o.get("type").and_then(|t| t.as_str()) == Some("oracle_cards"))?
        .get("jsonl_download_uri")?.as_str().map(str::to_string)
}

/// Lowercased name → art URLs from the bulk file as served: gzipped JSON
/// Lines, one card object per line, decoded a line at a time.
fn bulk_map_from_jsonl_gz(gz: &[u8]) -> Result<std::collections::HashMap<String, ArtUrls>, String> {
    use std::io::BufRead;
    let mut map = std::collections::HashMap::new();
    let lines = std::io::BufReader::new(flate2::read::MultiGzDecoder::new(gz)).lines();
    for (i, line) in lines.enumerate() {
        let line = line.map_err(|e| format!("decompressing the bulk file: {e}"))?;
        if line.trim().is_empty() { continue; }
        let c: BulkCard = serde_json::from_str(&line)
            .map_err(|e| format!("bulk file line {}: {e}", i + 1))?;
        let key = c.name.to_lowercase();
        let urls = c.best_urls();
        if !urls.is_empty() {
            map.entry(key).or_insert(urls);
        }
    }
    if map.is_empty() {
        return Err("the bulk file held no card images".into());
    }
    Ok(map)
}

#[cfg(test)]
mod art_bulk_tests {
    use super::*;

    /// Five rows of Scryfall's `oracle_cards` file as served on 2026-10-06,
    /// shared with arcana-gen's loader tests.
    const SAMPLE_JSONL_GZ: &[u8] =
        include_bytes!("../../arcana-gen/testdata/oracle-cards-sample.jsonl.gz");

    #[test]
    fn index_names_the_jsonl_download() {
        // `GET /bulk-data` as recorded 2026-10-06, trimmed to two entries.
        let idx: serde_json::Value = serde_json::from_str(r#"{"object":"list","has_more":false,"data":[
            {"object":"bulk_data","type":"oracle_cards","updated_at":"2026-10-06T21:01:59.184+00:00","name":"Oracle Cards","jsonl_download_uri":"https://data.scryfall.io/oracle-cards/oracle-cards-20261006210159.jsonl.gz","compressed_size":24597036},
            {"object":"bulk_data","type":"unique_artwork","updated_at":"2026-10-06T21:02:33.960+00:00","name":"Unique Artwork","jsonl_download_uri":"https://data.scryfall.io/unique-artwork/unique-artwork-20261006210233.jsonl.gz","compressed_size":37840653}
        ]}"#).unwrap();
        assert_eq!(
            oracle_cards_jsonl_uri(&idx).as_deref(),
            Some("https://data.scryfall.io/oracle-cards/oracle-cards-20261006210159.jsonl.gz"),
        );
    }

    #[test]
    fn bulk_map_reads_the_gzipped_jsonl_file() {
        let map = bulk_map_from_jsonl_gz(SAMPLE_JSONL_GZ).expect("sample parses");
        assert_eq!(map.len(), 5);
        let bears = &map["grizzly bears"];
        assert!(bears.full.as_deref().is_some_and(|u| u.contains("/normal/")));
        assert!(bears.art.as_deref().is_some_and(|u| u.contains("/art_crop/")));
        // A transform card has no top-level image; its front face's is used.
        let delver = &map["delver of secrets // insectile aberration"];
        assert!(delver.full.as_deref().is_some_and(|u| u.contains("/front/")));
    }

    #[test]
    fn bulk_map_refuses_a_truncated_file() {
        // Every line is intact; only the CRC and length trailer is missing.
        assert!(bulk_map_from_jsonl_gz(&SAMPLE_JSONL_GZ[..SAMPLE_JSONL_GZ.len() - 8]).is_err());
    }
}

/// Live progress of the bulk art download (see `post_art_warm_all`).
#[derive(Default)]
struct WarmState {
    running: AtomicBool,
    total: AtomicUsize,
    done: AtomicUsize,
    failed: AtomicUsize,
}

#[derive(Serialize)]
struct WarmStatus {
    running: bool,
    total: usize,
    done: usize,
    failed: usize,
}

impl ArtCache {
    fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let client = reqwest::Client::builder()
            .user_agent("Arcana/0.1 (card-art proxy)")
            .build()
            .expect("reqwest client");
        Self {
            dir,
            client,
            gate: tokio::sync::Mutex::new(Instant::now()),
            bulk: tokio::sync::RwLock::new(None),
            warm: WarmState::default(),
        }
    }

    /// Ensure the name→CDN-URL map is loaded: in-memory → a fresh on-disk copy →
    /// download from Scryfall (and persist). Once loaded, ALL art (on-demand and
    /// the full download) resolves from the CDN, so the rate-limited API is only a
    /// last-resort fallback. Best-effort; returns false on failure.
    async fn ensure_bulk(&self) -> bool {
        if self.bulk.read().await.is_some() {
            return true;
        }
        if let Some(map) = self.load_bulk_from_disk().await {
            *self.bulk.write().await = Some(map);
            return true;
        }
        match self.load_bulk().await {
            Ok(map) => {
                self.save_bulk_to_disk(&map).await;
                *self.bulk.write().await = Some(map);
                true
            }
            Err(e) => {
                eprintln!("arcana-web: no Scryfall bulk art map ({e}); \
                           card art falls back to the rate-limited API");
                false
            }
        }
    }

    fn map_path(&self) -> PathBuf { self.dir.join("bulk-map.tsv") }

    /// Load the cached name→URL map if present and < 14 days old (TSV: name\tURL).
    async fn load_bulk_from_disk(&self) -> Option<std::collections::HashMap<String, ArtUrls>> {
        let p = self.map_path();
        let age = tokio::fs::metadata(&p).await.ok()?.modified().ok()?.elapsed().ok()?;
        if age > Duration::from_secs(14 * 24 * 3600) {
            return None; // stale — re-download so newly-added cards get URLs
        }
        let data = tokio::fs::read_to_string(&p).await.ok()?;
        let mut map = std::collections::HashMap::new();
        for line in data.lines() {
            // `name<TAB>full<TAB>art`. A line without the art column is the old
            // 2-column format → bail so the bulk map re-downloads WITH art crops.
            let mut it = line.splitn(3, '\t');
            let (Some(n), Some(full), art) = (it.next(), it.next(), it.next()) else { continue; };
            let Some(art) = art else { return None; };
            let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
            map.insert(n.to_string(), ArtUrls { full: opt(full), art: opt(art) });
        }
        (!map.is_empty()).then_some(map)
    }
    async fn save_bulk_to_disk(&self, map: &std::collections::HashMap<String, ArtUrls>) {
        let mut s = String::with_capacity(map.len() * 120);
        for (n, u) in map {
            s.push_str(n); s.push('\t');
            s.push_str(u.full.as_deref().unwrap_or("")); s.push('\t');
            s.push_str(u.art.as_deref().unwrap_or("")); s.push('\n');
        }
        cache_file(&self.map_path(), s.as_bytes()).await;
    }
    async fn load_bulk(&self) -> Result<std::collections::HashMap<String, ArtUrls>, String> {
        // 1) bulk-data index → the oracle_cards download URI (on the CDN).
        const INDEX: &str = "https://api.scryfall.com/bulk-data";
        let idx_bytes = self.client.get(INDEX).send().await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("{INDEX}: {e}"))?
            .bytes().await.map_err(|e| format!("{INDEX}: {e}"))?;
        let idx: serde_json::Value = serde_json::from_slice(&idx_bytes)
            .map_err(|e| format!("{INDEX}: {e}"))?;
        let uri = oracle_cards_jsonl_uri(&idx)
            .ok_or_else(|| format!("{INDEX} names no oracle_cards jsonl_download_uri"))?;
        // 2) the bulk file (one big CDN download), parsed into name→image URL
        //    on a blocking thread: it is ~200 MB once decompressed.
        let bytes = self.client.get(&uri).send().await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("{uri}: {e}"))?
            .bytes().await.map_err(|e| format!("{uri}: {e}"))?;
        tokio::task::spawn_blocking(move || bulk_map_from_jsonl_gz(&bytes))
            .await.map_err(|e| e.to_string())?
    }

    fn warm_status(&self) -> WarmStatus {
        WarmStatus {
            running: self.warm.running.load(Ordering::Relaxed),
            total: self.warm.total.load(Ordering::Relaxed),
            done: self.warm.done.load(Ordering::Relaxed),
            failed: self.warm.failed.load(Ordering::Relaxed),
        }
    }

    /// Disk path for a card's image `variant` ("" = full card, "art" = art
    /// crop). Full keeps its legacy `{hash}.jpg` name so existing caches stay
    /// valid; variants get a `{hash}_{variant}.jpg` suffix.
    fn path_for(&self, name: &str, variant: &str) -> PathBuf {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        name.to_lowercase().hash(&mut h);
        let base = format!("{:016x}", h.finish());
        let file = if variant.is_empty() {
            format!("{base}.jpg")
        } else {
            format!("{base}_{variant}.jpg")
        };
        self.dir.join(file)
    }

    /// Cached image bytes for `name` at `variant` ("" full card / "art" art
    /// crop), fetching + caching from Scryfall on a miss. `None` if the fetch
    /// fails (the client then shows its art fallback). The art crop is cached
    /// to disk the same way as the full card, so it's persistent + downloadable.
    async fn fetch(&self, name: &str, variant: &str) -> Option<Vec<u8>> {
        let path = self.path_for(name, variant);
        if let Ok(bytes) = tokio::fs::read(&path).await {
            return Some(bytes);
        }
        // Prefer the bulk-data CDN URL (not rate-limited → parallel-safe).
        let cdn = self.bulk.read().await.as_ref()
            .and_then(|m| m.get(&name.to_lowercase()).map(|u| u.for_variant(variant)))
            .flatten();
        let bytes = if let Some(url) = cdn {
            let resp = self.client.get(&url).send().await.ok()?;
            if !resp.status().is_success() { return None; }
            resp.bytes().await.ok()?.to_vec()
        } else {
            // Fallback: resolve via the rate-limited API (hold the gate across a
            // ≥90ms spacing sleep so these stay ≤~11/s). `version=art_crop`
            // yields the illustration for the "art" variant.
            {
                let mut last = self.gate.lock().await;
                const MIN: Duration = Duration::from_millis(90);
                let since = last.elapsed();
                if since < MIN { tokio::time::sleep(MIN - since).await; }
                *last = Instant::now();
            }
            let mut query = vec![("format", "image"), ("exact", name)];
            if variant == "art" { query.push(("version", "art_crop")); }
            let resp = self.client
                .get("https://api.scryfall.com/cards/named")
                .query(&query)
                .send().await.ok()?;
            if !resp.status().is_success() { return None; }
            resp.bytes().await.ok()?.to_vec()
        };
        cache_file(&path, &bytes).await;
        Some(bytes)
    }
}

/// Write `bytes` to `path` so that whoever reads `path` finds the file that
/// was there before or the whole new one, never part of one: the bytes go to
/// a name of their own beside it and are renamed into place. A cached image
/// is served for 30 days to whoever asks, so one cut short by a full disk or
/// a stop mid-write was served from then on and never fetched again. On
/// failure nothing is left at either name.
async fn write_whole(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut name = path.file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?
        .to_os_string();
    // Two requests for one card may be writing it at once.
    name.push(format!(".{}.{}.part", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let part = path.with_file_name(name);
    let written = match tokio::fs::write(&part, bytes).await {
        Ok(()) => tokio::fs::rename(&part, path).await,
        Err(e) => Err(e),
    };
    if written.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    written
}

/// [`write_whole`] for a cache: a file that cannot be written is fetched
/// again next time, which is said once and not for every card of a warm-up.
async fn cache_file(path: &std::path::Path, bytes: &[u8]) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Err(e) = write_whole(path, bytes).await {
        if !SAID.swap(true, Ordering::Relaxed) {
            eprintln!("[arcana-web] cannot write the art cache ({}): {e}; \
                       images are fetched again until it can be", path.display());
        }
    }
}

#[derive(Debug, Deserialize)]
struct ActionRequest {
    index: usize,
}

#[derive(Debug, Deserialize)]
struct AutoTapRequest {
    object_id: ObjectId,
    /// Permanents to leave untapped. With this, even an empty list, the
    /// answer only offers the ways and nothing is tapped or played.
    #[serde(default)]
    keep: Option<Vec<ObjectId>>,
    /// Exactly what to tap or exile to help pay for a card. This too only
    /// asks for the ways.
    #[serde(default)]
    with: Option<Vec<ObjectId>>,
}

impl AutoTapRequest {
    fn wish(self) -> Option<PayWish> {
        (self.keep.is_some() || self.with.is_some())
            .then(|| PayWish { keep: self.keep.unwrap_or_default(), with: self.with })
    }
}

/// `POST /play` and `/m/play` body: a suggested play's actions, in order.
#[derive(Debug, Deserialize)]
struct PlayRequest {
    plan: Vec<arcana_core::actions::Action>,
}

#[derive(Debug, Deserialize)]
struct BottomRequest {
    ids: Vec<ObjectId>,
}

#[derive(Debug, Deserialize)]
struct ImportRequest {
    text: String,
}

/// `/suggest` query: `?deep=true` runs the heavier "deepen" budget; omitted or
/// `?deep=false` runs the snappy auto budget.
#[derive(Debug, Deserialize)]
struct SuggestQuery {
    #[serde(default)]
    deep: bool,
}

#[derive(Debug, Deserialize)]
struct LegalityRequest {
    #[serde(default)]
    main: Vec<(CardId, u32)>,
    #[serde(default)]
    sideboard: Vec<(CardId, u32)>,
    spec: FormatSpec,
}

/// `POST /export` body: a deck to write as text, its cards as `[name, count]`.
/// By name and not by id: a deck a browser has kept since an earlier build
/// has that build's ids, and the names it was kept with.
#[derive(Debug, Deserialize)]
struct ExportRequest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    main: Vec<(String, u32)>,
    #[serde(default)]
    sideboard: Vec<(String, u32)>,
}

#[derive(Debug, Default, Deserialize)]
struct NewRequest {
    seed: Option<u64>,
    /// The human's deck (seat 0). Ignored if too small / has unregistered ids.
    deck: Option<Vec<CardId>>,
    /// The opponent's deck (seat 1). If absent, the bot mirrors the human's deck.
    opponent: Option<Vec<CardId>>,
    /// Full match setup from the World Stage. When present it takes precedence
    /// over the legacy `deck`/`opponent` fields and is built via
    /// `GameCore::from_match_config` (so a bad config yields a 400, not a
    /// silent fallback). The legacy fields remain for the deckbuilder's
    /// "Play this deck" path until the Stage replaces it.
    config: Option<MatchConfig>,
}

/// A deck is playable if it passes the shared trust-boundary validation
/// (opening-hand minimum, size cap, every id registered — a bad submission
/// falls back to the sample deck rather than risking an engine panic).
fn deck_is_valid(reg: &CardRegistry, deck: &[CardId]) -> bool {
    arcana_web::validate_deck(reg, deck).is_ok()
}

/// `POST /lobby/create` body — host a networked match with your deck/identity.
#[derive(Debug, Deserialize)]
struct CreateMatchRequest {
    #[serde(default)]
    profile: PlayerProfile,
    #[serde(default)]
    identity: DeckIdentity,
    deck: Vec<CardId>,
}

/// `POST /lobby/join` body — join an open lobby by code with your deck/identity.
#[derive(Debug, Deserialize)]
struct JoinMatchRequest {
    code: String,
    #[serde(default)]
    profile: PlayerProfile,
    #[serde(default)]
    identity: DeckIdentity,
    deck: Vec<CardId>,
}

/// `GET /lobby/info?code=XXXX` query.
#[derive(Debug, Deserialize)]
struct LobbyQuery {
    code: String,
}

/// `GET /m/suggest` query — a [`MatchRef`]'s fields plus the `deep` flag.
/// Named one by one: a `#[serde(flatten)]`ed `MatchRef` reached the query
/// parser as strings, so `seat` never parsed and every request was a 400,
/// which the client reads as no lines (A1.5cj).
#[derive(Debug, Deserialize)]
struct MatchSuggestQuery {
    code: String,
    seat: PlayerId,
    token: String,
    #[serde(default)]
    deep: bool,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: String,
}

fn err(msg: impl Into<String>) -> Json<ErrorBody> {
    Json(ErrorBody { error: msg.into() })
}

/// A semi-fresh seed for "new game" when the client doesn't pin one.
fn time_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Answer a question about the catalog, off the async threads and off the solo
/// game's: the catalog never changes, so no game is needed to read it, and one
/// that is thinking keeps nobody waiting. A panic ends this answer alone, with
/// a 500 that does not repeat what the panic said.
async fn ask_catalog<T: Send + 'static>(
    app: &AppState, what: &'static str, f: impl FnOnce(&CardRegistry) -> T + Send + 'static,
) -> Result<T, Response> {
    let failed = || (StatusCode::INTERNAL_SERVER_ERROR,
        err(format!("the server could not answer this ({what})"))).into_response();
    let leave = app.asking.clone().acquire_owned().await.map_err(|_| failed())?;
    let reg = app.reg;
    tokio::task::spawn_blocking(move || {
        // Held by the work and not by the request: whoever asked may be gone
        // before it is done. A panic gives it back too.
        let _leave = leave;
        f(reg)
    }).await.map_err(|e| {
        eprintln!("[arcana-web] {what}: {e}");
        failed()
    })
}

/// Every card's name, once each and in order.
fn all_card_names(reg: &CardRegistry) -> Vec<String> {
    let mut names: Vec<String> = reg.iter()
        .filter_map(|(_, def)| reg.interner().resolve(def.name).map(|s| s.to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The SOLO game worker thread: owns the single local [`GameCore`] (vs the bot)
/// and serves its commands sequentially. Questions about the catalog do not come
/// here ([`ask_catalog`] answers them). Networked matches do NOT go through
/// here — each runs on its own thread (see [`arcana_web::matchmaking`]) — so the
/// solo bot's thinking can't block networked play and vice versa.
fn run_worker(
    mut rx: mpsc::UnboundedReceiver<Command>, reg: &'static CardRegistry, games: Arc<GameStore>,
    reviewer: Arc<Reviewer>,
) {
    let mut core = GameCore::new(reg, time_seed());
    core.keep_in(games.clone());
    core.review_in(reviewer.clone());
    // Persists across `New` so the player's auto-pass choice survives a new game.
    let mut auto_pass = AutoPass::default();
    core.set_auto_pass(auto_pass);
    // Likewise the player's stops.
    let mut stops = Stops::default();

    // Panic containment (W-3/C-3): every arm goes through `contain`, so an
    // engine invariant panic answers one request with an error instead of killing this thread (which previously
    // left EVERY solo endpoint on `worker_gone` 500s until a server restart).
    // Sound because `Session::apply` steps a CLONE — the pre-action state
    // survives a panic.
    const WHAT: &str = "solo worker";
    while let Some(cmd) = rx.blocking_recv() {
        match cmd {
            Command::State(reply) => {
                if let Ok(s) = arcana_web::contain(WHAT, || Ok(core.snapshot())) {
                    let _ = reply.send(s);
                }
            }
            Command::Action { index, reply } => {
                let res = arcana_web::contain(WHAT,
                    || core.apply_index(index).map_err(|e| e.to_string()));
                let _ = reply.send(res);
            }
            Command::Combat { sub, reply } => {
                let res = arcana_web::contain(WHAT,
                    || core.apply_combat(sub).map_err(|e| e.to_string()));
                let _ = reply.send(res);
            }
            Command::AutoTap { target, wish, reply } => {
                let res = arcana_web::contain(WHAT, || match &wish {
                    None => core.auto_tap_and_cast(target),
                    Some(wish) => core.ways_to_cast_paying(arcana_web::HUMAN, target, wish),
                }.map_err(|e| e.to_string()));
                let _ = reply.send(res);
            }
            Command::Play { plan, reply } => {
                let res = arcana_web::contain(WHAT,
                    || core.apply_plan(&plan).map_err(|e| e.to_string()));
                let _ = reply.send(res);
            }
            Command::Activate { source, keep, reply } => {
                let res = arcana_web::contain(WHAT, || match &keep {
                    None => core.auto_tap_and_activate(source),
                    Some(keep) => core.ways_to_activate_keeping(arcana_web::HUMAN, source, keep),
                }.map_err(|e| e.to_string()));
                let _ = reply.send(res);
            }
            Command::SetAutoPass { level, stops: chosen, reply } => {
                auto_pass = level;
                if let Some(c) = chosen { stops = c; }
                if let Ok(s) = arcana_web::contain(WHAT, || {
                    core.set_auto_pass(level);
                    core.set_stops_for(arcana_web::HUMAN, stops);
                    Ok(core.snapshot())
                }) {
                    let _ = reply.send(s);
                }
            }
            Command::PassUntil { target, reply } => {
                if let Ok(s) = arcana_web::contain(WHAT, || Ok(core.pass_until(target))) {
                    let _ = reply.send(s);
                }
            }
            Command::Bottom { ids, reply } => {
                let res = arcana_web::contain(WHAT,
                    || core.bottom_cards(ids).map_err(|e| e.to_string()));
                let _ = reply.send(res);
            }
            Command::Suggest { deep, reply } => {
                let _ = reply.send(
                    arcana_web::contain(WHAT, || Ok(core.suggest(deep))).unwrap_or_default());
            }
            Command::New { seed, deck, opponent, config, reply } => {
                // A World Stage MatchConfig takes precedence and surfaces build
                // errors (→ 400); the legacy deck/opponent path always succeeds.
                let built: Result<GameCore, String> = arcana_web::contain(WHAT,
                    || match config {
                        Some(mut cfg) => {
                            if cfg.seed == 0 {
                                cfg.seed = seed.unwrap_or_else(time_seed); // 0 = "pick one"
                            }
                            GameCore::from_match_config(reg, &cfg)
                        }
                        None => {
                            let seed = seed.unwrap_or_else(time_seed);
                            Ok(match deck.filter(|d| deck_is_valid(reg, d)) {
                                Some(human) => {
                                    // Bot plays the chosen opponent deck, else mirrors.
                                    let bot = opponent.filter(|d| deck_is_valid(reg, d))
                                        .unwrap_or_else(|| human.clone());
                                    GameCore::new_with_decks(reg, seed, human, bot)
                                }
                                None => GameCore::new(reg, seed), // sample mirror
                            })
                        }
                    });
                // Keep the prior game on a bad config, or on an opening that
                // panics; report the error.
                let _ = reply.send(built.and_then(|c| arcana_web::deal(&mut core, c, WHAT, |c| {
                    c.keep_in(games.clone());
                    c.review_in(reviewer.clone());
                    c.set_auto_pass(auto_pass); // preserve the player's choice
                    c.set_stops_for(arcana_web::HUMAN, stops);
                })));
            }
            Command::PlayOn { summary, game, upto, reply } => {
                let built = arcana_web::contain(WHAT,
                    || GameCore::play_on(reg, &summary, &game, upto, time_seed()));
                // The game on the table stays as it was if this one cannot be
                // built or panics in its first snapshot.
                let _ = reply.send(built.and_then(|c| arcana_web::deal(&mut core, c, WHAT, |c| {
                    c.keep_in(games.clone());
                    c.review_in(reviewer.clone());
                    c.set_auto_pass(auto_pass);
                    c.set_stops_for(arcana_web::HUMAN, stops);
                })));
            }
        }
    }
}

/// Lost-worker fallback (the worker thread should outlive the server).
fn worker_gone() -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, err("game worker is unavailable")).into_response()
}

/// The hub, the front page (D58): the game to play, with Play its one lit
/// action, and the places beneath. Play opens the table at `/duel`.
async fn hub() -> Html<&'static str> {
    Html(HUB_HTML)
}

/// The play screen. Reachable at `/duel` once a match has begun.
async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

/// The deck collection / management page (lineage + version history).
async fn decks() -> Html<&'static str> {
    Html(DECKS_HTML)
}

/// The finished games. The page itself is open like the others; the games it
/// asks for are the host's alone.
async fn games_page() -> Html<&'static str> {
    Html(GAMES_HTML)
}

#[derive(Debug, Serialize)]
struct GameList {
    /// False when the server was told to keep no games.
    keeping: bool,
    games: Vec<arcana_web::savedgame::Summary>,
    /// Files in the directory this build cannot read.
    unreadable: usize,
}

/// Run a saved-game operation off the async threads: it reads or unlinks files.
async fn with_games<T: Send + 'static>(
    app: &AppState, f: impl FnOnce(&GameStore) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let games = app.games.clone();
    tokio::task::spawn_blocking(move || f(&games)).await.unwrap_or_else(|e| Err(e.to_string()))
}

async fn list_games(State(app): State<AppState>) -> Response {
    if !app.games.enabled() {
        return Json(GameList { keeping: false, games: Vec::new(), unreadable: 0 }).into_response();
    }
    match with_games(&app, |g| g.list()).await {
        Ok((games, unreadable)) => Json(GameList { keeping: true, games, unreadable }).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, err(e)).into_response(),
    }
}

async fn get_game(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    match with_games(&app, move |g| g.load(&id)).await {
        Ok(body) => ([(axum::http::header::CONTENT_TYPE, "application/json")], body).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, err(e)).into_response(),
    }
}

async fn delete_game(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    match with_games(&app, move |g| g.delete(&id)).await {
        Ok(()) => Json(serde_json::json!({ "deleted": true })).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, err(e)).into_response(),
    }
}

/// Where a review stands, as the page reads it.
fn review_response(looked: Result<Look, String>) -> Response {
    match looked {
        Ok(Look::Ready(review)) => ([(axum::http::header::CONTENT_TYPE, "application/json")],
            format!("{{\"state\":\"ready\",\"review\":{review}}}")).into_response(),
        Ok(Look::Unasked) => Json(serde_json::json!({ "state": "unasked" })).into_response(),
        Ok(Look::Queued) => Json(serde_json::json!({ "state": "queued" })).into_response(),
        Ok(Look::Scoring { done, of }) =>
            Json(serde_json::json!({ "state": "scoring", "done": done, "of": of })).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, err(e)).into_response(),
    }
}

/// A game's review, or how far along it is. The first look at a game with no
/// review asks for one.
async fn get_review(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    let reviewer = app.reviewer.clone();
    review_response(tokio::task::spawn_blocking(move || reviewer.look(&id, Whose::Player)).await
        .unwrap_or_else(|e| Err(e.to_string())))
}

/// The review of the other seat's choices, if it was asked for.
async fn get_opponent_review(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    let reviewer = app.reviewer.clone();
    review_response(tokio::task::spawn_blocking(move || reviewer.look(&id, Whose::Opponent)).await
        .unwrap_or_else(|e| Err(e.to_string())))
}

/// Ask for it.
async fn post_opponent_review(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    let reviewer = app.reviewer.clone();
    review_response(tokio::task::spawn_blocking(move || reviewer.request(&id, Whose::Opponent)).await
        .unwrap_or_else(|e| Err(e.to_string())))
}

#[derive(Debug, Deserialize)]
struct PlayOnRequest {
    /// The move to take the game up before; the number of moves is its end.
    #[serde(rename = "move")]
    upto: usize,
}

/// Put a saved game back on the table as it stood before one of its moves.
async fn post_play_on(
    State(app): State<AppState>, Path(id): Path<String>, Json(req): Json<PlayOnRequest>,
) -> Response {
    let (summary, game) = match with_games(&app, move |g| g.open(&id)).await {
        Ok(found) => found,
        Err(e) => return (StatusCode::NOT_FOUND, err(e)).into_response(),
    };
    if req.upto >= game.actions.len() {
        return (StatusCode::BAD_REQUEST, err("the game was over by then")).into_response();
    }
    let (reply, rx) = oneshot::channel();
    let cmd = Command::PlayOn { summary: Box::new(summary), game: Box::new(game), upto: req.upto, reply };
    if app.tx.send(cmd).is_err() { return worker_gone(); }
    match rx.await {
        Ok(Ok(_)) => Json(serde_json::json!({ "playing": true })).into_response(),
        Ok(Err(e)) => (StatusCode::CONFLICT, err(e)).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn deckbuilder() -> Html<&'static str> {
    Html(DECK_HTML)
}

/// `/library` was the library's own page before it became a switch on Decks
/// (D58): a link kept from then opens the library there, with what it asked.
async fn library_moved(uri: axum::http::Uri) -> Redirect {
    Redirect::permanent(&uri.query().map_or("/decks?view=library".to_string(), |q| format!("/decks?view=library&{q}")))
}

/// Something from the library, read off the async threads: the first look
/// reads every list in the folder.
async fn with_library<T: Send + 'static>(
    app: &AppState, f: impl FnOnce(&arcana_web::library::Library, &CardRegistry) -> T + Send + 'static,
) -> Result<T, Response> {
    let (library, reg) = (app.library.clone(), app.reg);
    tokio::task::spawn_blocking(move || f(&library, reg)).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, err(e.to_string())).into_response())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LibraryQuery {
    group: Option<String>,
    q: String,
    colors: String,
    all: bool,
    offset: usize,
    limit: usize,
    id: String,
}

async fn list_library(State(app): State<AppState>, Query(q): Query<LibraryQuery>) -> Response {
    let query = arcana_web::library::Query {
        group: q.group, q: q.q, colors: q.colors, all: q.all, offset: q.offset, limit: q.limit,
    };
    match with_library(&app, move |lib, reg| lib.find(reg, &query)).await {
        Ok(found) => Json(found).into_response(),
        Err(e) => e,
    }
}

async fn get_library_deck(State(app): State<AppState>, Query(q): Query<LibraryQuery>) -> Response {
    match with_library(&app, move |lib, reg| lib.open(reg, &q.id)).await {
        Ok(Ok(opened)) => Json(opened).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, err(e)).into_response(),
        Err(e) => e,
    }
}

async fn get_library_random(State(app): State<AppState>, Query(q): Query<LibraryQuery>) -> Response {
    let seed = time_seed();
    match with_library(&app, move |lib, reg| lib.random(reg, q.group.as_deref(), seed)).await {
        Ok(Ok(opened)) => Json(opened).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, err(e)).into_response(),
        Err(e) => e,
    }
}

/// How each deck did in the kept games. The page is open like the others; the
/// rows it asks for hold both players' hands, so they are the host's alone.
async fn analysis_page() -> Html<&'static str> {
    Html(ANALYSIS_HTML)
}

/// `/records` was this page's address before Analysis took its place (D58):
/// a link kept from then still opens the page, with what it asked for.
async fn records_moved(uri: axum::http::Uri) -> Redirect {
    Redirect::permanent(&uri.query().map_or("/analysis".to_string(), |q| format!("/analysis?{q}")))
}

/// Something read from the kept games' rows, off the async threads: the first
/// look reads every game.
async fn with_rows<T: Send + 'static>(
    app: &AppState,
    f: impl FnOnce(&arcana_web::deckrecord::RowCache, &GameStore, &CardRegistry) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (rows, games, reg) = (app.rows.clone(), app.games.clone(), app.reg);
    tokio::task::spawn_blocking(move || f(&rows, &games, reg)).await.unwrap_or_else(|e| Err(e.to_string()))
}

async fn list_records(State(app): State<AppState>) -> Response {
    if !app.games.enabled() {
        return Json(arcana_web::deckrecord::Records { keeping: false, rows: Vec::new(), unreadable: 0 })
            .into_response();
    }
    match with_rows(&app, |rows, games, reg| rows.rows(games, reg)).await {
        Ok(records) => Json(records).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, err(e)).into_response(),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RecordQuery {
    /// A list's key, as its rows give it.
    key: String,
}

/// What the list with this key entails, from the newest game that played it.
async fn get_record_odds(State(app): State<AppState>, Query(q): Query<RecordQuery>) -> Response {
    match with_rows(&app, move |rows, games, reg| rows.odds(games, reg, &q.key)).await {
        Ok(odds) => Json(odds).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, err(e)).into_response(),
    }
}

/// The shared design-token stylesheet, served with the right content-type so the
/// browser caches/parses it as CSS (both pages `<link>` it).
async fn theme_css() -> Response {
    ([(axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8")], THEME_CSS).into_response()
}

/// The shared frontend module (card component, theme switcher, zoom, Api client).
/// A vendored asset (fonts, the Mana stylesheet, licences); see
/// [`arcana_web::assets`]. They change only with the binary, so a day's cache.
async fn asset(Path(path): Path<String>) -> Response {
    match arcana_web::assets::get(&path) {
        Some(a) => (
            [
                (axum::http::header::CONTENT_TYPE, a.content_type),
                (axum::http::header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            a.bytes,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "no such asset").into_response(),
    }
}
async fn app_js() -> Response {
    (
        [(axum::http::header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
        .into_response()
}

/// The built-in deck formats (static — the UI populates a selector and the legality
/// engine treats built-in and user-defined specs identically).
async fn get_formats() -> Json<Vec<FormatSpec>> {
    Json(builtin_formats())
}

async fn post_import(State(app): State<AppState>, body: String) -> Response {
    let req: ImportRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /import body: {e}"))).into_response()
        }
    };
    match ask_catalog(&app, "a deck to import", move |reg| resolve_import(reg, &req.text)).await {
        Ok(found) => Json(found).into_response(),
        Err(e) => e,
    }
}

/// `POST /export`: a deck as text, written by [`deck_text`] and by nothing
/// else, so that what a page exports is what `/import` reads. It reads
/// nothing of the catalog.
async fn post_export(body: String) -> Response {
    let req: ExportRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /export body: {e}"))).into_response()
        }
    };
    fn named(part: &[(String, u32)]) -> Vec<(&str, u32)> { part.iter().map(|(n, c)| (n.as_str(), *c)).collect() }
    Json(serde_json::json!({ "text": deck_text(&req.name, &named(&req.main), &named(&req.sideboard)) })).into_response()
}

async fn post_legality(State(app): State<AppState>, body: String) -> Response {
    let req: LegalityRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /legality body: {e}"))).into_response()
        }
    };
    match ask_catalog(&app, "a deck's legality", move |reg| check_legality(&req.main, &req.sideboard, &req.spec, reg)).await {
        Ok(found) => Json(found).into_response(),
        Err(e) => e,
    }
}

/// The keyword glossary (base name -> reminder text). Static — no game state, so
/// the frontend fetches it once and caches it for the card-zoom chips.
async fn get_glossary() -> Json<std::collections::BTreeMap<String, String>> {
    Json(
        arcana_core::glossary::keyword_glossary()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

async fn get_state(State(app): State<AppState>) -> Response {
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::State(reply)).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(resp) => Json(resp).into_response(),
        Err(_) => worker_gone(),
    }
}

// ---- Networked match endpoints ------------------------------------------
// The lobby (host/join/info/leave) + per-seat play routes (`/m/*`). These run
// DIRECTLY in the async handlers against `app.matches` (the solo `/state`,
// `/action`, … routes still go through the solo worker). Lobby ops + auth happen
// under the registry lock (no game work); play ops route to the per-match game
// thread and await AFTER releasing the lock, so a slow op in one match never
// stalls the registry or another match.

/// Poison-tolerant registry lock (W-3). Game panics are contained on their own
/// threads, and `Matches` holds no half-updated invariants between method
/// calls — so if a panic ever does poison this lock, recover the data instead
/// of cascading panics through every networked handler and the reaper.
fn lock_matches(m: &std::sync::Mutex<Matches>) -> std::sync::MutexGuard<'_, Matches> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Resolve `(code, seat, token)` to a [`MatchSender`] (or a 400 Response).
/// The lock is released before the caller awaits the match thread.
fn route_match(app: &AppState, at: &MatchRef)
    -> Result<arcana_web::matchmaking::MatchSender, Response>
{
    lock_matches(&app.matches)
        .route(&at.code, at.seat, &at.token)
        .map_err(|msg| (StatusCode::BAD_REQUEST, err(msg)).into_response())
}

/// Turn a per-seat play result into a Response, publishing a change notice to
/// open sockets and flagging the match Over on game end. For MUTATING ops only
/// — a pure read must use [`match_read_response`], or every poll would fan out
/// WS re-fetches to both clients (W-6 read-broadcast amplification).
fn match_play_response(app: &AppState, code: &str, res: Result<StateResponse, String>) -> Response {
    match res {
        Ok(resp) => {
            let _ = app.changes.send(code.to_string());
            if resp.view.game_over.is_some() {
                lock_matches(&app.matches).mark_over(code);
            }
            Json(resp).into_response()
        }
        Err(msg) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
    }
}

/// [`match_play_response`] minus the change broadcast: a read observes state,
/// it doesn't change it. (Marking a finished game Over stays — idempotent and
/// it lets the reaper retire the match no matter who noticed first.)
fn match_read_response(app: &AppState, code: &str, res: Result<StateResponse, String>) -> Response {
    match res {
        Ok(resp) => {
            if resp.view.game_over.is_some() {
                lock_matches(&app.matches).mark_over(code);
            }
            Json(resp).into_response()
        }
        Err(msg) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
    }
}

/// A refused seat: 429 when a limit was in the way, 400 otherwise.
fn refused(r: arcana_web::matchmaking::Refusal) -> Response {
    if r.limit { too_many(r.why) } else { (StatusCode::BAD_REQUEST, err(r.why)).into_response() }
}

async fn lobby_create(
    State(app): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, body: String,
) -> Response {
    let req: CreateMatchRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /lobby/create body: {e}"))).into_response(),
    };
    let res = lock_matches(&app.matches).create_from(Some(peer.ip()), req.profile, req.identity, req.deck);
    match res {
        Ok(cred) => Json(cred).into_response(),
        Err(r) => refused(r),
    }
}

async fn lobby_join(
    State(app): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, body: String,
) -> Response {
    let req: JoinMatchRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /lobby/join body: {e}"))).into_response(),
    };
    let res = lock_matches(&app.matches)
        .join_from(Some(peer.ip()), &req.code, req.profile, req.identity, req.deck);
    match res {
        Ok(cred) => {
            // Tell the host's waiting socket (if any) the game has started.
            let _ = app.changes.send(req.code);
            Json(cred).into_response()
        }
        Err(r) => refused(r),
    }
}

async fn lobby_info(State(app): State<AppState>, Query(q): Query<LobbyQuery>) -> Response {
    let mut matches = lock_matches(&app.matches);
    match matches.info(&q.code) {
        Some(info) => Json(info).into_response(),
        None => (StatusCode::NOT_FOUND, err(matches.absent(&q.code))).into_response(),
    }
}

/// `GET /lobby/unrestored`: the matches and lobbies found on disk at startup
/// that this build could not take up again, each with the reason and its
/// file. Host only: a file holds both players' cards.
async fn lobby_unrestored(State(app): State<AppState>) -> Response {
    Json(lock_matches(&app.matches).unrestored()).into_response()
}

async fn match_state(State(app): State<AppState>, Query(at): Query<MatchRef>) -> Response {
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_read_response(&app, &at.code, sender.state(at.seat).await)
}

async fn match_action(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let req: ActionRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/action body: {e}"))).into_response(),
    };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.action(at.seat, req.index).await)
}

async fn match_combat(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let sub: CombatSubmission = match serde_json::from_str(&body) {
        Ok(s) => s,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/combat body: {e}"))).into_response(),
    };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.combat(at.seat, sub).await)
}

async fn match_autotap(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let req: AutoTapRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/autotap body: {e}"))).into_response(),
    };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.auto_tap(at.seat, req.object_id, req.wish()).await)
}

async fn match_play(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let req: PlayRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/play body: {e}"))).into_response(),
    };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.play(at.seat, req.plan).await)
}

async fn match_activate(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let req: AutoTapRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/activate body: {e}"))).into_response(),
    };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.activate(at.seat, req.object_id, req.keep).await)
}

async fn match_bottom(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let req: BottomRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/bottom body: {e}"))).into_response(),
    };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.bottom(at.seat, req.ids).await)
}

async fn match_autopass(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let req: AutoPassRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/autopass body: {e}"))).into_response(),
    };
    let level = match req.level.as_str() {
        "full_control" => AutoPass::FullControl,
        "default" => AutoPass::Default,
        // Legacy values from stale clients: "none" was full manual; "stops"/"full"
        // both fold into the smart default.
        "none" => AutoPass::FullControl,
        "stops" | "full" => AutoPass::Default,
        other => return (StatusCode::BAD_REQUEST, err(format!("unknown auto-pass level: {other}"))).into_response(),
    };
    let stops = match requested_stops(&req) { Ok(s) => s, Err(r) => return r };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.set_auto_pass(at.seat, level, stops).await)
}

async fn match_pass_until(State(app): State<AppState>, Query(at): Query<MatchRef>, body: String) -> Response {
    let req: PassUntilRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, err(format!("invalid /m/pass-until body: {e}"))).into_response(),
    };
    let Some(target) = parse_pass_until(&req.until) else {
        return (StatusCode::BAD_REQUEST, err(format!("unknown pass-until target: {}", req.until))).into_response();
    };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(r) => return r };
    match_play_response(&app, &at.code, sender.pass_until(at.seat, target).await)
}

/// `GET /m/suggest`: the seat's ranked lines, worked out on its match's
/// thread. A seat waits for [`SEAT_SUGGESTIONS`] at most and is refused past
/// that; [`SUGGESTIONS_AT_ONCE`] matches work on theirs at a time, and the
/// rest wait their turn here, before anything is asked of their thread.
async fn match_suggest(State(app): State<AppState>, Query(q): Query<MatchSuggestQuery>) -> Response {
    let at = MatchRef { code: q.code, seat: q.seat, token: q.token };
    let sender = match route_match(&app, &at) { Ok(s) => s, Err(_) => return Json(Vec::<Suggestion>::new()).into_response() };
    let Some(place) = app.suggesting.take(&at.code, at.seat, SEAT_SUGGESTIONS) else {
        return too_many(format!(
            "this seat is already waiting for {SEAT_SUGGESTIONS} suggestions, the most allowed; ask again when one is back"));
    };
    let Ok(turn) = app.thinking.clone().acquire_owned().await else {
        return (StatusCode::INTERNAL_SERVER_ERROR, err("the server could not answer this (suggestions)")).into_response();
    };
    // Both go with the question and come back when it is answered, whether or
    // not whoever asked is still there.
    Json(sender.suggest(at.seat, q.deep, (place, turn)).await).into_response()
}

async fn match_leave(State(app): State<AppState>, Query(at): Query<MatchRef>) -> Response {
    let res = lock_matches(&app.matches).leave(&at.code, at.seat, &at.token);
    match res {
        Ok(()) => {
            // Notify the opponent's socket so it learns the match is gone.
            let _ = app.changes.send(at.code);
            Json(serde_json::json!({"ok": true})).into_response()
        }
        Err(msg) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
    }
}

/// `GET /m/alive`: a seat says it is still taken. The reaper ends a match
/// whose seat has been silent past its timeout, and an open socket speaks for
/// its seat from a timer; a client whose socket is down, or that never got
/// one, has nothing to send while its player thinks, and asks here. It reads
/// nothing of the game and changes nothing in it: [`Matches::route`] checks
/// the seat's token as for every `/m/*` route and marks the seat seen.
///
/// [`Matches::route`]: arcana_web::matchmaking::Matches::route
async fn match_alive(State(app): State<AppState>, Query(at): Query<MatchRef>) -> Response {
    match route_match(&app, &at) {
        Ok(_) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(refused) => refused,
    }
}

/// Server-push channel for a networked seat. On connect (and on every change to
/// this match) it pushes the seat's freshly-projected `StateResponse` as JSON;
/// when the match is gone it pushes `{"ended":true,"reason":…}` and closes. The
/// client still submits ACTIONS over the REST `/m/*` routes — this socket is
/// push-only, replacing the poll loop.
///
/// A seat has [`SEAT_SOCKETS`] of these at most; one more is refused before
/// it is opened. A request that is not the seat's is not counted against it:
/// its socket is told why and closed at once, as before.
async fn match_ws(
    ws: WebSocketUpgrade, State(app): State<AppState>, Query(at): Query<MatchRef>,
) -> Response {
    let seated = lock_matches(&app.matches).route(&at.code, at.seat, &at.token).is_ok();
    let place = match seated.then(|| app.sockets.take(&at.code, at.seat, SEAT_SOCKETS)) {
        Some(None) => return too_many(format!(
            "this seat already has {SEAT_SOCKETS} sockets open, the most allowed; close one to open another")),
        Some(place) => place,
        None => None,
    };
    ws.max_message_size(SOCKET_MESSAGE_BYTES).max_frame_size(SOCKET_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let _place = place;
            match_ws_loop(socket, app, at).await
        })
}

async fn match_ws_loop(mut socket: WebSocket, app: AppState, at: MatchRef) {
    let mut sub = app.changes.subscribe();
    // Initial sync (also authenticates: a bad code/seat/token closes the socket).
    if !push_match_state(&mut socket, &app, &at).await {
        return;
    }
    // Keepalive: while this socket is open and its client answers, mark the
    // seat alive so the reaper (which times out silent seats) doesn't drop a
    // connected-but-quiet client between game actions. Stops when the socket
    // closes → the seat goes stale.
    //
    // Each tick pings the client. A browser answers a ping by itself, so a
    // client from which nothing has come since the tick before, a pong or
    // any other frame, is not there any more, though its connection never
    // closed: the socket is closed for it. The first tick is at once and
    // has no tick before it.
    let mut keepalive = tokio::time::interval(app.socket_keepalive);
    let mut heard = true;
    loop {
        tokio::select! {
            _ = keepalive.tick() => {
                if !heard {
                    return;
                }
                // A match that went without a word to its sockets (finished,
                // then cleared for a new lobby) is not waited on for ever.
                if !lock_matches(&app.matches).touch(&at.code, at.seat) {
                    let _ = push_match_state(&mut socket, &app, &at).await;
                    return;
                }
                heard = false;
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    return;
                }
            }
            changed = sub.recv() => match changed {
                Ok(code) if code == at.code => {
                    if !push_match_state(&mut socket, &app, &at).await { return; }
                }
                Ok(_) => {}                                  // a different match
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !push_match_state(&mut socket, &app, &at).await { return; }
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None => return,
                Some(Err(_)) => return,
                // Client frames are ignored, but each says the client is there.
                Some(Ok(_)) => heard = true,
            },
        }
    }
}

/// Fetch this seat's view from its match thread and send it. Returns `false`
/// (close the socket) on a send failure or when the match is gone (after sending
/// an `ended` notice).
async fn push_match_state(socket: &mut WebSocket, app: &AppState, at: &MatchRef) -> bool {
    let route = lock_matches(&app.matches).route(&at.code, at.seat, &at.token);
    let sender = match route {
        Ok(s) => s,
        Err(reason) => {
            let end = serde_json::json!({ "ended": true, "reason": reason }).to_string();
            let _ = socket.send(Message::Text(end.into())).await;
            return false;
        }
    };
    match sender.state(at.seat).await {
        Ok(state) => {
            if state.view.game_over.is_some() {
                lock_matches(&app.matches).mark_over(&at.code);
            }
            let json = serde_json::to_string(&state).unwrap_or_default();
            socket.send(Message::Text(json.into())).await.is_ok()
        }
        Err(reason) => {
            let end = serde_json::json!({ "ended": true, "reason": reason }).to_string();
            let _ = socket.send(Message::Text(end.into())).await;
            false
        }
    }
}

/// Ranked suggested lines for the human's current decision (coach mode).
/// Returns `[]` (200) when there is no real choice; the value-MC rollouts run on
/// the worker thread, so a heavy `?deep=true` request briefly blocks other
/// commands (acceptable for the single-user local game; noted for multiplayer).
async fn get_suggest(State(app): State<AppState>, Query(q): Query<SuggestQuery>) -> Response {
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::Suggest { deep: q.deep, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(s) => Json(s).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn post_action(State(app): State<AppState>, body: String) -> Response {
    let req: ActionRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /action body: {e}"))).into_response()
        }
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::Action { index: req.index, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn post_combat(State(app): State<AppState>, body: String) -> Response {
    let sub: CombatSubmission = match serde_json::from_str(&body) {
        Ok(s) => s,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /combat body: {e}"))).into_response()
        }
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::Combat { sub, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn post_autotap(State(app): State<AppState>, body: String) -> Response {
    let req: AutoTapRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /autotap body: {e}"))).into_response()
        }
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::AutoTap { target: req.object_id, wish: req.wish(), reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn post_play(State(app): State<AppState>, body: String) -> Response {
    let req: PlayRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /play body: {e}"))).into_response()
        }
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::Play { plan: req.plan, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
        Err(_) => worker_gone(),
    }
}

#[derive(Debug, Deserialize)]
struct AutoPassRequest {
    level: String,
    /// The player's stops in [`Stops::code`]'s form; absent keeps them.
    #[serde(default)]
    stops: Option<String>,
}

/// The stops an [`AutoPassRequest`] carries: `Ok(None)` when it has none.
fn requested_stops(req: &AutoPassRequest) -> Result<Option<Stops>, Response> {
    match &req.stops {
        None => Ok(None),
        Some(code) => Stops::from_code(code).map(Some).ok_or_else(|| {
            (StatusCode::BAD_REQUEST, err(format!("invalid stops: {code}"))).into_response()
        }),
    }
}

/// `POST /pass-until` and `/m/pass-until` body — the one-shot skip directive.
#[derive(Debug, Deserialize)]
struct PassUntilRequest {
    until: String,
}

/// Wire values for [`PassUntil`] (mirrors the AutoPass string mapping).
fn parse_pass_until(s: &str) -> Option<PassUntil> {
    match s {
        "combat" => Some(PassUntil::Combat),
        "end_of_turn" => Some(PassUntil::EndOfTurn),
        "my_next_turn" => Some(PassUntil::MyNextTurn),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct ArtRequest {
    name: String,
    /// "art" → the illustration crop; absent/anything else → the full card.
    #[serde(default)]
    crop: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WarmRequest {
    names: Vec<String>,
}

#[derive(Debug, Serialize)]
struct WarmResponse {
    requested: usize,
    ok: usize,
    failed: usize,
}

/// Pre-download (warm) the art cache for a batch of card names so the deckbuilder
/// doesn't trickle images in. Cache hits are instant; misses fetch through the
/// same throttle as `/art`. The client sends modest batches and shows progress.
async fn post_art_warm(State(app): State<AppState>, body: String) -> Response {
    let req: WarmRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /art/warm body: {e}"))).into_response()
        }
    };
    let mut ok = 0usize;
    let requested = req.names.len().min(200); // bound work per request
    for name in req.names.into_iter().take(200) {
        if app.art.fetch(&name, "").await.is_some() {
            ok += 1;
        }
    }
    Json(WarmResponse { requested, ok, failed: requested - ok }).into_response()
}

/// Start (or report) a background job that downloads + caches art for EVERY card
/// in the catalog so the whole collection is available locally/offline. Runs one
/// at a time; already-cached cards are skipped instantly. Poll `/art/warm-status`
/// for progress. ~8k cards at the throttle ≈ 12–15 min the first time.
async fn post_art_warm_all(State(app): State<AppState>) -> Response {
    if app.art.warm.running.swap(true, Ordering::SeqCst) {
        return Json(app.art.warm_status()).into_response(); // already running
    }
    let names = match ask_catalog(&app, "the card names", all_card_names).await {
        Ok(names) => names,
        Err(e) => { app.art.warm.running.store(false, Ordering::SeqCst); return e; }
    };
    app.art.warm.total.store(names.len(), Ordering::SeqCst);
    app.art.warm.done.store(0, Ordering::SeqCst);
    app.art.warm.failed.store(0, Ordering::SeqCst);
    let art = app.art.clone();
    tokio::spawn(async move {
        // One bulk-data download gives CDN URLs for every card, so the image
        // pulls below go straight to the (unthrottled) CDN in parallel.
        art.ensure_bulk().await;
        let sem = Arc::new(tokio::sync::Semaphore::new(12));
        let mut handles = Vec::with_capacity(names.len());
        for name in names {
            let art = art.clone();
            let sem = sem.clone();
            handles.push(tokio::spawn(async move {
                let _permit = sem.acquire_owned().await;
                if art.fetch(&name, "").await.is_none() {
                    art.warm.failed.fetch_add(1, Ordering::Relaxed);
                }
                // Also cache the art crop (illustration) so it's available
                // offline like the full card; best-effort (not counted failed).
                let _ = art.fetch(&name, "art").await;
                art.warm.done.fetch_add(1, Ordering::Relaxed);
            }));
        }
        for h in handles { let _ = h.await; }
        art.warm.running.store(false, Ordering::Relaxed);
    });
    Json(app.art.warm_status()).into_response()
}

async fn get_art_warm_status(State(app): State<AppState>) -> Response {
    Json(app.art.warm_status()).into_response()
}

/// Cached/proxied card art (see [`ArtCache`]). Long-lived cache headers so the
/// browser also caches it; a miss/failure 404s and the client shows its fallback.
async fn get_art(State(app): State<AppState>, Query(q): Query<ArtRequest>) -> Response {
    let variant = if q.crop.as_deref() == Some("art") { "art" } else { "" };
    match app.art.fetch(&q.name, variant).await {
        Some(bytes) => (
            [
                (axum::http::header::CONTENT_TYPE, "image/jpeg"),
                (axum::http::header::CACHE_CONTROL, "public, max-age=2592000"),
            ],
            bytes,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "art unavailable").into_response(),
    }
}

async fn post_autopass(State(app): State<AppState>, body: String) -> Response {
    let req: AutoPassRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /autopass body: {e}"))).into_response()
        }
    };
    let level = match req.level.as_str() {
        "full_control" => AutoPass::FullControl,
        "default" => AutoPass::Default,
        // Legacy values from stale clients.
        "none" => AutoPass::FullControl,
        "stops" | "full" => AutoPass::Default,
        other => {
            return (StatusCode::BAD_REQUEST, err(format!("unknown auto-pass level: {other}"))).into_response()
        }
    };
    let stops = match requested_stops(&req) { Ok(s) => s, Err(r) => return r };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::SetAutoPass { level, stops, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(resp) => Json(resp).into_response(),
        Err(_) => worker_gone(),
    }
}

/// `GET /decks/store?profile=<id>` — the profile's synced deck store (Phase
/// 2.2). 204 for a fresh profile; 404-equivalent errors surface as 400s with a
/// message. Open on the LAN by design: a profile id is the capability.
async fn get_deck_store(State(app): State<AppState>, Query(q): Query<ProfileQuery>) -> Response {
    if !app.decks.enabled() {
        return (StatusCode::SERVICE_UNAVAILABLE, err("deck sync is disabled")).into_response();
    }
    match app.decks.load(&q.profile) {
        Ok(Some(body)) => (
            [(axum::http::header::CONTENT_TYPE, "application/json")], body,
        ).into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
    }
}

/// `PUT /decks/store?profile=<id>` — store the full envelope. A stale `rev`
/// gets 409 with the stored envelope so the client can adopt it.
async fn put_deck_store(
    State(app): State<AppState>, Query(q): Query<ProfileQuery>, body: String,
) -> Response {
    use arcana_web::deckstore::SaveOutcome;
    if !app.decks.enabled() {
        return (StatusCode::SERVICE_UNAVAILABLE, err("deck sync is disabled")).into_response();
    }
    match app.decks.save(&q.profile, &body) {
        Ok(SaveOutcome::Saved(rev)) =>
            Json(serde_json::json!({ "saved": true, "rev": rev.0 })).into_response(),
        Ok(SaveOutcome::Stale { stored, .. }) => (
            StatusCode::CONFLICT,
            [(axum::http::header::CONTENT_TYPE, "application/json")], stored,
        ).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct ProfileQuery {
    profile: String,
}

async fn post_pass_until(State(app): State<AppState>, body: String) -> Response {
    let req: PassUntilRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /pass-until body: {e}"))).into_response()
        }
    };
    let Some(target) = parse_pass_until(&req.until) else {
        return (StatusCode::BAD_REQUEST, err(format!("unknown pass-until target: {}", req.until))).into_response();
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::PassUntil { target, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(resp) => Json(resp).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn post_activate(State(app): State<AppState>, body: String) -> Response {
    let req: AutoTapRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /activate body: {e}"))).into_response()
        }
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::Activate { source: req.object_id, keep: req.keep, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn post_bottom(State(app): State<AppState>, body: String) -> Response {
    let req: BottomRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, err(format!("invalid /bottom body: {e}"))).into_response()
        }
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::Bottom { ids: req.ids, reply }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, err(msg)).into_response(),
        Err(_) => worker_gone(),
    }
}

async fn post_search(State(app): State<AppState>, body: String) -> Response {
    // Lenient: an empty body asks for every card. What is sent is capped
    // (the catalog is some twenty thousand cards); the count is not.
    let mut query: CardSearch = serde_json::from_str(&body).unwrap_or_default();
    query.limit = Some(query.limit.unwrap_or(200).min(2000));
    match ask_catalog(&app, "a card search", move |reg| arcana_web::cardsearch::find(reg, &query)).await {
        Ok(Ok(found)) => Json(found).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, err(why)).into_response(),
        Err(e) => e,
    }
}

async fn get_sample_deck(State(app): State<AppState>) -> Response {
    match ask_catalog(&app, "the sample deck", |reg| arcana_ai::deckeval::sample_deck(reg, arcana_web::DECK_SEED)).await {
        Ok(found) => Json(found).into_response(),
        Err(e) => e,
    }
}

/// `POST /deck-identity` → derive the default presentation identity (colors,
/// signature portrait, archetype, faction name) for a decklist. The Stage uses
/// it to render a deck as a faction; the player can then override any field.
/// Body: `{ "deck": [cardId,…], "name": "optional saved name" }`.
/// `GET /personalities` → the built-in roster of AI rivals (the Stage's foe
/// gallery): each a named opponent with an agenda, difficulty, deck, and
/// derived identity. The frontend renders them as gallery cards; selecting one
/// fills the opponent seat of the posted `MatchConfig`.
async fn get_personalities(State(app): State<AppState>) -> Response {
    match ask_catalog(&app, "the opponents", personalities).await {
        Ok(found) => Json(found).into_response(),
        Err(e) => e,
    }
}

async fn post_deck_identity(State(app): State<AppState>, body: String) -> Response {
    #[derive(serde::Deserialize, Default)]
    struct Req {
        #[serde(default)]
        deck: Vec<CardId>,
        #[serde(default)]
        name: Option<String>,
    }
    let req: Req = serde_json::from_str(&body).unwrap_or_default();
    match ask_catalog(&app, "a deck's identity", move |reg| deck_identity_view(reg, &req.deck, req.name)).await {
        Ok(found) => Json(found).into_response(),
        Err(e) => e,
    }
}

/// What `/new` was asked for. No body asks for the default game (a seed
/// from the clock, the sample decks). A body that is there and cannot be
/// read is refused: dealing the default game in its place would take the
/// game on the table away from a player who asked for something else.
fn new_request(body: &str) -> Result<NewRequest, String> {
    if body.trim().is_empty() {
        return Ok(NewRequest::default());
    }
    serde_json::from_str(body).map_err(|e| format!("couldn't read the new game's settings: {e}"))
}

async fn post_new(State(app): State<AppState>, body: String) -> Response {
    let req = match new_request(&body) {
        Ok(req) => req,
        Err(e) => return (StatusCode::BAD_REQUEST, err(e)).into_response(),
    };
    let (reply, rx) = oneshot::channel();
    if app.tx.send(Command::New {
        seed: req.seed, deck: req.deck, opponent: req.opponent, config: req.config, reply,
    }).is_err() {
        return worker_gone();
    }
    match rx.await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, err(e)).into_response(),
        Err(_) => worker_gone(),
    }
}

#[tokio::main]
async fn main() {
    // Build + leak the catalog once; shared by the solo worker and every match
    // thread (it's `&'static`, Send + Sync, so it crosses thread boundaries free).
    let reg: &'static CardRegistry = Box::leak(Box::new(arcana_cards::build_catalog()));
    let art_dir = std::env::var("ARCANA_ART_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| match std::env::var("HOME") {
            Ok(h) => PathBuf::from(h).join(".cache/arcana/art"),
            Err(_) => std::env::temp_dir().join("arcana-art"),
        });
    let match_state_dir = std::env::var("MATCH_STATE_DIR").ok().map(std::path::PathBuf::from);
    // Deck-store persistence: default ON under the user's data dir (decks are
    // user data — losing them to an unset env var would be worse than the
    // disk write). `ARCANA_DECK_STORE` overrides the location; set it to an
    // empty string to disable (the client then stays localStorage-only).
    let deck_dir = match std::env::var("ARCANA_DECK_STORE") {
        Ok(v) if v.is_empty() => None,
        Ok(v) => Some(PathBuf::from(v)),
        Err(_) => match std::env::var("HOME") {
            Ok(h) => Some(PathBuf::from(h).join(".local/share/arcana/decks")),
            Err(_) => Some(std::env::temp_dir().join("arcana-decks")),
        },
    };
    // Finished solo games, kept by default beside the decks. Set
    // `ARCANA_GAME_STORE` to keep them elsewhere, or to an empty string to keep
    // none.
    let game_dir = match std::env::var("ARCANA_GAME_STORE") {
        Ok(v) if v.is_empty() => None,
        Ok(v) => Some(PathBuf::from(v)),
        Err(_) => Some(std::env::var("HOME").map_or_else(
            |_| std::env::temp_dir().join("arcana-games"),
            |h| PathBuf::from(h).join(".local/share/arcana/games"))),
    };
    // Deck lists to play with and against: a folder of Arena or MTGO text
    // files, one folder inside it per format. `ARCANA_DECK_LIBRARY` names
    // another folder; an empty string keeps no library.
    let library_dir = match std::env::var("ARCANA_DECK_LIBRARY") {
        Ok(v) if v.is_empty() => None,
        Ok(v) => Some(PathBuf::from(v)),
        Err(_) => Some(std::env::var("HOME").map_or_else(
            |_| std::env::temp_dir().join("arcana-library"),
            |h| PathBuf::from(h).join(".local/share/arcana/library"))),
    };
    let state = build_state(reg, art_dir, match_state_dir, deck_dir, game_dir, library_dir);
    // Warm the bulk name→CDN-URL map in the background so on-demand art resolves
    // from the (unthrottled) CDN instead of the rate-limited API. Instant once
    // the map is cached to disk; ~30–60s the very first time.
    {
        let art = state.art.clone();
        tokio::spawn(async move { art.ensure_bulk().await; });
    }
    // Reaper: drop networked matches whose player vanished (no contact past the
    // timeout) so the surviving client isn't frozen forever, and lobbies whose
    // host stopped polling /lobby/info. MATCH_TIMEOUT_SECS (default 60) — a live
    // client bumps last-seen via every REST call + a 20s WS keepalive, and a
    // waiting host polls every 1.5s, so only a truly gone peer trips it.
    // Notifies the survivor's WS.
    {
        let matches = state.matches.clone();
        let changes = state.changes.clone();
        let timeout = std::time::Duration::from_secs(
            std::env::var("MATCH_TIMEOUT_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(60),
        );
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
            loop {
                tick.tick().await;
                let stale = lock_matches(&matches).reap_stale(timeout);
                for code in stale {
                    let _ = changes.send(code); // survivor's WS re-fetches → `ended`
                }
            }
        });
    }

    let app = router(state);

    // Port is overridable via PORT; HOST too (default loopback). Set
    // HOST=0.0.0.0 to expose the server on the LAN so a friend can join.
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let host: IpAddr = std::env::var("HOST").ok()
        .and_then(|h| h.parse().ok())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let addr = SocketAddr::new(host, port);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("failed to bind {addr}: {e}"));
    if host.is_loopback() {
        println!("arcana-web listening on http://{addr}  (open it in a browser)");
    } else {
        println!("arcana-web listening on http://{addr}  (LAN: a friend opens \
                  http://<this-machine's-IP>:{port} ; solo controls stay host-only)");
    }
    // ConnectInfo lets `guard_local_only` see the peer IP (loopback vs LAN).
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .await
        .expect("server error");
}

/// The server's shared state, with the solo game's worker thread spawned
/// behind it. `main` reads the environment and calls this; the HTTP tests
/// call it with scratch directories.
fn build_state(
    reg: &'static CardRegistry,
    art_dir: PathBuf,
    match_state_dir: Option<PathBuf>,
    deck_dir: Option<PathBuf>,
    game_dir: Option<PathBuf>,
    library_dir: Option<PathBuf>,
) -> AppState {
    let games = Arc::new(GameStore::new(game_dir));
    let reviewer = Reviewer::start(games.clone(), reg, Default::default());
    let (tx, rx) = mpsc::unbounded_channel::<Command>();
    // Server-push bus: a handler announces a changed match code, open /m/ws tasks
    // re-fetch + push. Capacity is generous; lagged receivers just resync.
    let (changes, _) = broadcast::channel::<String>(256);
    // The SOLO game lives on its own thread (the bot's `advance` rollouts stay
    // off the async runtime). Networked matches each get their own thread too.
    std::thread::Builder::new()
        .name("arcana-game".into())
        .spawn({
            let (games, reviewer) = (games.clone(), reviewer.clone());
            move || run_worker(rx, reg, games, reviewer)
        })
        .expect("spawn game worker");
    let matches = Arc::new(std::sync::Mutex::new(
        Matches::new(reg, time_seed(), match_state_dir).with_secret_seeds()));
    AppState {
        tx,
        art: Arc::new(ArtCache::new(art_dir)),
        changes,
        matches,
        decks: Arc::new(arcana_web::deckstore::DeckStore::new(deck_dir)),
        games,
        reviewer,
        library: Arc::new(arcana_web::library::Library::new(library_dir)),
        rows: Arc::default(),
        reg,
        asking: Arc::new(tokio::sync::Semaphore::new(CATALOG_QUESTIONS_AT_ONCE)),
        sockets: Arc::default(),
        suggesting: Arc::default(),
        thinking: Arc::new(tokio::sync::Semaphore::new(SUGGESTIONS_AT_ONCE)),
        socket_keepalive: SOCKET_KEEPALIVE,
    }
}

/// Every route, with `state` applied. Building it binds no socket, so the
/// HTTP tests drive it with `tower::ServiceExt::oneshot`.
fn router(state: AppState) -> Router {
    // SOLO routes drive the host's single local game. On a LAN bind they're
    // restricted to the host machine (loopback) so a guest can't reset or play
    // the host's solo game; the networked /lobby + /m/* routes stay open.
    let solo = Router::new()
        .route("/state", get(get_state))
        .route("/suggest", get(get_suggest))
        .route("/action", post(post_action))
        .route("/combat", post(post_combat))
        .route("/autotap", post(post_autotap))
        .route("/play", post(post_play))
        .route("/activate", post(post_activate))
        .route("/autopass", post(post_autopass))
        .route("/pass-until", post(post_pass_until))
        .route("/bottom", post(post_bottom))
        .route("/new", post(post_new))
        .route("/games/store", get(list_games))
        .route("/games/store/{id}", get(get_game).delete(delete_game))
        .route("/games/store/{id}/review", get(get_review))
        .route("/games/store/{id}/review/opponent", get(get_opponent_review).post(post_opponent_review))
        .route("/games/store/{id}/play-on", post(post_play_on))
        .route("/library/store", get(list_library))
        .route("/library/store/deck", get(get_library_deck))
        .route("/library/store/random", get(get_library_random))
        .route("/records/store", get(list_records))
        .route("/records/store/deck", get(get_record_odds))
        .route("/lobby/unrestored", get(lobby_unrestored))
        .layer(middleware::from_fn(guard_local_only));

    // Networked-match lobby + per-seat play (open on a LAN — that's the point),
    // with a body limit of their own.
    let duel = Router::new()
        .route("/lobby/create", post(lobby_create))
        .route("/lobby/join", post(lobby_join))
        .route("/lobby/info", get(lobby_info))
        .route("/m/state", get(match_state))
        .route("/m/action", post(match_action))
        .route("/m/combat", post(match_combat))
        .route("/m/autotap", post(match_autotap))
        .route("/m/play", post(match_play))
        .route("/m/activate", post(match_activate))
        .route("/m/bottom", post(match_bottom))
        .route("/m/autopass", post(match_autopass))
        .route("/m/pass-until", post(match_pass_until))
        .route("/m/suggest", get(match_suggest))
        .route("/m/leave", post(match_leave))
        .route("/m/alive", get(match_alive))
        .route("/m/ws", get(match_ws))
        .layer(DefaultBodyLimit::max(DUEL_BODY_BYTES));

    Router::new()
        .route("/", get(hub))
        .route("/duel", get(index))
        .route("/decks", get(decks))
        .route("/games", get(games_page))
        .route("/library", get(library_moved))
        .route("/analysis", get(analysis_page))
        .route("/records", get(records_moved))
        .route("/deck", get(deckbuilder))
        .route("/theme.css", get(theme_css))
        .route("/app.js", get(app_js))
        .route("/assets/{*path}", get(asset))
        .route("/formats", get(get_formats))
        .route("/import", post(post_import))
        .route("/export", post(post_export))
        .route("/legality", post(post_legality))
        .route("/sample-deck", get(get_sample_deck))
        .route("/deck-identity", post(post_deck_identity))
        .route("/personalities", get(get_personalities))
        .route("/glossary", get(get_glossary))
        .route("/search", post(post_search))
        // Per-profile deck-store sync (Phase 2.2) — open on the LAN like the
        // lobby: the unguessable profile id is the capability. The body limit
        // is the store's own cap, so an oversized store is refused with 413
        // before it is buffered (axum's default would refuse at 2 MiB).
        .route("/decks/store", get(get_deck_store).put(put_deck_store)
            .layer(DefaultBodyLimit::max(arcana_web::deckstore::MAX_STORE_BYTES)))
        .route("/art", get(get_art))
        .route("/art/warm", post(post_art_warm))
        .route("/art/warm-status", get(get_art_warm_status))
        // A full-catalog warm is a ~8k-fetch, minutes-long, disk-writing job —
        // host-only, like the solo controls (W-8). Per-card /art stays open so
        // a LAN opponent's board renders.
        .route("/art/warm-all",
            post(post_art_warm_all).route_layer(middleware::from_fn(guard_local_only)))
        .merge(duel)
        .merge(solo)
        .with_state(state)
}

/// Restrict the SOLO game routes to the host machine. Loopback peers (the host)
/// pass; on a LAN bind a remote peer gets a 403 (it should use the networked
/// lobby instead). When the peer IP is unknown (loopback-only bind without
/// connect-info) it allows — the dev default.
async fn guard_local_only(req: Request, next: Next) -> Response {
    let is_local = req.extensions().get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().is_loopback())
        .unwrap_or(true);
    if is_local {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN,
         err("this control is only available on the host machine — join from the front page instead"))
            .into_response()
    }
}

/// The HTTP layer (W-9), driven through [`router`] with `oneshot`, so no
/// socket is bound. `axum::serve` gives every request a `ConnectInfo`;
/// `oneshot` gives none, and [`guard_local_only`] admits a request without
/// one, so every request here carries a peer address set by hand, loopback
/// unless the test says otherwise.
#[cfg(test)]
mod cache_tests {
    use super::write_whole;
    use std::io::Read;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("arcana-web-cache-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// A cached file is replaced whole: someone reading the old one while
    /// the new one is written still reads the old one to its end, and no
    /// other file is left beside it (roadmap A1.5gk).
    #[tokio::test]
    async fn a_cached_file_is_replaced_whole() {
        let dir = scratch("whole");
        let path = dir.join("card.jpg");
        let old = vec![1u8; 300_000];
        write_whole(&path, &old).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), old);

        let mut reader = std::fs::File::open(&path).unwrap();
        let mut head = vec![0u8; 1000];
        reader.read_exact(&mut head).unwrap();
        write_whole(&path, &[2u8; 10]).await.unwrap();
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        assert_eq!(head.len() + rest.len(), old.len(), "the old file, to its end");
        assert!(rest.iter().all(|&b| b == 1));

        assert_eq!(std::fs::read(&path).unwrap(), vec![2u8; 10]);
        assert_eq!(names(&dir), ["card.jpg"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A write that fails leaves nothing behind and says so.
    #[tokio::test]
    async fn a_failed_cache_write_leaves_nothing() {
        let dir = scratch("failed");
        let missing = dir.join("no-such-folder").join("card.jpg");
        assert!(write_whole(&missing, b"image").await.is_err());
        // The name is taken by a folder: the bytes are written beside it
        // and cannot be renamed over it.
        let taken = dir.join("card.jpg");
        std::fs::create_dir(&taken).unwrap();
        assert!(write_whole(&taken, b"image").await.is_err());
        assert_eq!(names(&dir), ["card.jpg"], "no part file is left");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod http_tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const LOOPBACK: [u8; 4] = [127, 0, 0, 1];
    const LAN_PEER: [u8; 4] = [192, 168, 1, 20];
    /// No card has this id; a deck holding it must be refused at the boundary.
    const UNKNOWN_CARD: CardId = CardId::MAX;

    fn catalog() -> &'static CardRegistry {
        static REG: std::sync::OnceLock<&'static CardRegistry> = std::sync::OnceLock::new();
        REG.get_or_init(|| Box::leak(Box::new(arcana_cards::build_catalog())))
    }

    fn good_deck() -> Vec<CardId> {
        arcana_ai::deckeval::sample_deck(catalog(), arcana_web::DECK_SEED)
    }

    fn bad_deck() -> Vec<CardId> {
        let mut deck = good_deck();
        deck[0] = UNKNOWN_CARD;
        deck
    }

    /// The router over fresh scratch directories, removed on drop. With
    /// `deck_store` false, sync is disabled as `ARCANA_DECK_STORE=""` does.
    struct Server { app: Router, dir: PathBuf }

    impl Drop for Server {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); }
    }

    fn server(tag: &str, deck_store: bool) -> Server { server_keeping(tag, deck_store, true) }

    fn server_keeping(tag: &str, deck_store: bool, game_store: bool) -> Server {
        let dir = std::env::temp_dir()
            .join(format!("arcana-web-http-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let decks = deck_store.then(|| dir.join("decks"));
        let games = game_store.then(|| dir.join("games"));
        Server { app: router(build_state(catalog(), dir.join("art"), None, decks, games, Some(dir.join("library")))), dir }
    }

    /// The server's games are seeded from the operating system, not from the
    /// stream that makes the join codes (roadmap A1.5gl).
    #[tokio::test]
    async fn the_server_asks_for_secret_game_seeds() {
        let s = server("secret-seeds", false);
        let state = build_state(catalog(), s.dir.join("art"), None, None, None, Some(s.dir.join("library")));
        assert!(lock_matches(&state.matches).secret_seeds());
    }

    /// Every command the solo worker takes is run inside `contain`.
    #[test]
    fn the_solo_worker_contains_every_command() {
        let source = include_str!("main.rs");
        let body = |head: &str| source.split(head).nth(1).unwrap().split("\n}\n").next().unwrap();
        let worker = body("\nfn run_worker(");
        let arms: Vec<&str> = worker.split("\n            Command::").skip(1).collect();
        let named = body("\nenum Command {").lines()
            .filter(|l| l.strip_prefix("    ").is_some_and(|l| l.starts_with(|c: char| c.is_ascii_uppercase()))).count();
        assert_eq!(arms.len(), named, "one arm a command");
        let bare: Vec<&str> = arms.iter().filter(|a| !a.contains("contain("))
            .map(|a| a.split([' ', '(']).next().unwrap()).collect();
        assert!(bare.is_empty(), "run outside contain: {bare:?}");
    }

    /// Every question about the catalog alone, as anyone on the network asks it.
    fn catalog_questions(deck: &[CardId]) -> [(&'static str, &'static str, String); 6] {
        let main: Vec<(CardId, u32)> = deck.iter().map(|&id| (id, 1)).collect();
        [
            ("POST", "/search", "{}".into()),
            ("POST", "/import", serde_json::json!({ "text": "4 Forest" }).to_string()),
            ("POST", "/legality", serde_json::json!({ "main": main, "sideboard": [], "spec": builtin_formats()[0] }).to_string()),
            ("GET", "/sample-deck", String::new()),
            ("POST", "/deck-identity", serde_json::json!({ "deck": deck }).to_string()),
            ("GET", "/personalities", String::new()),
        ]
    }

    /// The solo game answers nobody here: its commands are taken in and never
    /// read, as while the bot thinks. Every question about the catalog is
    /// answered all the same.
    #[tokio::test]
    async fn catalog_questions_do_not_wait_for_the_solo_game() {
        let mut s = server("busy", false);
        let mut state = build_state(catalog(), s.dir.join("art"), None, None, None, Some(s.dir.join("library")));
        let (tx, mut unread) = mpsc::unbounded_channel();
        state.tx = tx;
        s.app = router(state.clone());
        let soon = Duration::from_secs(20);
        for (method, uri, body) in catalog_questions(&good_deck()) {
            let (status, said) = tokio::time::timeout(soon, send(&s, LAN_PEER, method, uri, body)).await
                .unwrap_or_else(|_| panic!("{uri} waited for the solo game"));
            assert_eq!(status, StatusCode::OK, "{uri}: {said}");
            assert!(said.len() > 2, "{uri} said nothing: {said}");
        }
        // The seventh: what the art download asks, without the download.
        let names = tokio::time::timeout(soon, ask_catalog(&state, "the card names", all_card_names)).await.unwrap().unwrap();
        assert!(names.len() > 1000 && names.windows(2).all(|w| w[0] < w[1]), "{} names", names.len());
        assert!(unread.try_recv().is_err(), "the solo game was asked");
        // And the game itself does wait, so the test would have seen it.
        let state = tokio::time::timeout(Duration::from_millis(200), send(&s, LOOPBACK, "GET", "/state", ""));
        assert!(state.await.is_err(), "the solo game answered");
    }

    /// Only so many questions are worked on at once, however many are asked,
    /// and one that panics gives its place back. Its panic is not repeated to
    /// whoever asked.
    #[tokio::test]
    async fn catalog_questions_take_turns_and_a_panic_gives_its_turn_back() {
        let s = server("turns", false);
        let state = build_state(catalog(), s.dir.join("art"), None, None, None, Some(s.dir.join("library")));
        for _ in 0..CATALOG_QUESTIONS_AT_ONCE + 1 {
            let resp = ask_catalog(&state, "a test", |_| -> () { panic!("private to the host") }).await.unwrap_err();
            assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
            let said = axum::body::to_bytes(resp.into_body(), 1 << 16).await.unwrap();
            assert!(!String::from_utf8_lossy(&said).contains("private"), "{said:?}");
        }
        let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let asked: Vec<_> = (0..12).map(|_| {
            let (state, now, most) = (state.clone(), now.clone(), most.clone());
            tokio::spawn(async move {
                ask_catalog(&state, "a test", move |_| {
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    now.fetch_sub(1, Ordering::SeqCst);
                }).await.is_ok()
            })
        }).collect();
        for a in asked { assert!(a.await.unwrap()); }
        assert_eq!(most.load(Ordering::SeqCst), CATALOG_QUESTIONS_AT_ONCE);
    }

    /// A LAN peer may ask about the catalog, and may not start the download of
    /// every card's art, which asks for the names.
    #[tokio::test]
    async fn a_lan_peer_can_ask_about_the_catalog_and_not_download_it() {
        let s = server("reach", false);
        for (method, uri, body) in catalog_questions(&good_deck()) {
            let (status, said) = send(&s, LAN_PEER, method, uri, body).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {said}");
        }
        let (status, said) = send(&s, LAN_PEER, "POST", "/art/warm-all", "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{said}");
    }

    /// A card no catalog question can be asked about: its mana value
    /// overflows. Each question that reads it answers 500, and the solo game
    /// is still there, as is the next question.
    #[tokio::test]
    #[cfg_attr(not(debug_assertions), ignore = "the card panics only where overflow is checked")]
    async fn a_catalog_question_that_panics_leaves_the_solo_game_running() {
        use arcana_core::mana::{ManaCost, ManaCostComponent};
        use arcana_core::registry::CardDefinition;
        use arcana_core::types::{Color, ColorSet, PtValue, TypeLine};
        let mut reg = arcana_cards::build_catalog();
        let name = reg.interner_mut().intern("Unreadable Ogre");
        let bad = reg.register(CardDefinition::new(name, arcana_core::objects::Characteristics {
            name,
            mana_cost: Some(ManaCost {
                components: vec![ManaCostComponent::Generic(u32::MAX), ManaCostComponent::Colored(Color::Red)],
            }),
            colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        }));
        let mut s = server("panics", false);
        s.app = router(build_state(
            Box::leak(Box::new(reg)), s.dir.join("art"), None, None, None, Some(s.dir.join("library"))));
        let (status, before) = send(&s, LOOPBACK, "GET", "/state", "").await;
        assert_eq!(status, StatusCode::OK, "{before}");
        for (method, uri, body) in [
            ("POST", "/search", "{}".to_string()),
            ("POST", "/deck-identity", format!(r#"{{"deck":[{bad}]}}"#)),
            ("GET", "/personalities", String::new()),
        ] {
            let (status, said) = send(&s, LAN_PEER, method, uri, body).await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{uri}: {said}");
            assert!(said.contains("could not answer") && !said.contains("overflow"), "{uri}: {said}");
            let (status, after) = send(&s, LOOPBACK, "GET", "/state", "").await;
            assert_eq!(status, StatusCode::OK, "after {uri}: {after}");
        }
        let (status, _) = send(&s, LAN_PEER, "GET", "/sample-deck", "").await;
        assert_eq!(status, StatusCode::OK);
    }

    /// A search that nests without end is refused, and the server is still
    /// there. Reading it used to overflow its thread's stack, which ends the
    /// process: a panic can be contained, that cannot.
    #[tokio::test]
    async fn a_search_that_nests_without_end_is_refused() {
        let s = server("nesting", false);
        for open in ["(", "-"] {
            let body = serde_json::json!({ "q": format!("{}elf", open.repeat(50_000)) }).to_string();
            let (status, said) = send(&s, LAN_PEER, "POST", "/search", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
            let (status, after) = send(&s, LOOPBACK, "GET", "/state", "").await;
            assert_eq!(status, StatusCode::OK, "{after}");
        }
    }

    /// One request from `peer`: the status and the body as text.
    async fn send(
        s: &Server, peer: [u8; 4], method: &str, uri: &str, body: impl Into<Body>,
    ) -> (StatusCode, String) {
        let mut req = axum::http::Request::builder()
            .method(method).uri(uri)
            .header("content-type", "application/json")
            .body(body.into()).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::from((peer, 40000))));
        let resp = s.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The front page is the hub, with the four places and no others, and the
    /// address Analysis had before it still opens it with what was asked (D58).
    #[tokio::test]
    async fn the_hub_is_the_front_page_and_the_old_addresses_still_open() {
        let s = server("hub", false);
        let (status, body) = send(&s, LAN_PEER, "GET", "/", "").await;
        assert_eq!(status, StatusCode::OK);
        let places: Vec<&str> = body.split("<nav class=\"places\"").nth(1).expect("the places")
            .split("</nav>").next().unwrap()
            .split("<a href=\"").skip(1).map(|a| a.split('"').next().unwrap()).collect();
        assert_eq!(places, ["/games", "/analysis", "/decks", "/deck"]);
        assert!(body.contains("id=\"begin\"") && body.contains(">Play</button>"), "the one action");

        for (asked, sent_to) in [("/records", "/analysis"), ("/records?deck=9342aaed4405ac21&pilot=bot:easy", "/analysis?deck=9342aaed4405ac21&pilot=bot:easy"),
                                 ("/library", "/decks?view=library"), ("/library?pick=foe", "/decks?view=library&pick=foe")] {
            let mut req = axum::http::Request::builder().uri(asked).body(Body::empty()).unwrap();
            req.extensions_mut().insert(ConnectInfo(SocketAddr::from((LAN_PEER, 40000))));
            let resp = s.app.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::PERMANENT_REDIRECT, "{asked}");
            assert_eq!(resp.headers()["location"], sent_to, "{asked}");
        }
        let (status, body) = send(&s, LAN_PEER, "GET", "/analysis", "").await;
        assert!(status == StatusCode::OK && body.contains("<title>Arcana — Analysis</title>"), "{status}");
    }

    fn lobby_body(deck: Vec<CardId>, code: Option<&str>) -> String {
        let mut v = serde_json::json!({ "deck": deck });
        if let Some(c) = code { v["code"] = c.into(); }
        v.to_string()
    }

    /// A deck-store envelope of exactly `len` bytes.
    fn envelope(rev: u64, len: usize) -> String {
        let head = format!(r#"{{"version":2,"rev":{rev},"decks":{{}},"pad":""#);
        let tail = r#""}"#;
        format!("{head}{}{tail}", "x".repeat(len - head.len() - tail.len()))
    }

    /// The vendored fonts and the Mana stylesheet are served with their media
    /// types, to a LAN guest as to the host; an unknown asset is a 404.
    #[tokio::test]
    async fn assets_are_served_with_their_media_types() {
        let s = server("assets", true);
        for (peer, uri, media, magic) in [
            (LAN_PEER, "/assets/fonts/Spectral-Regular.woff2", "font/woff2", &b"wOF2"[..]),
            (LOOPBACK, "/assets/fonts/FiraSans-Regular.woff2", "font/woff2", &b"wOF2"[..]),
            (LAN_PEER, "/assets/fonts/mana.woff2", "font/woff2", &b"wOF2"[..]),
            (LAN_PEER, "/assets/mana.css", "text/css; charset=utf-8", &b"/*"[..]),
            (LAN_PEER, "/assets/fonts/OFL-Spectral.txt", "text/plain; charset=utf-8", &b"Copyright"[..]),
        ] {
            let mut req = axum::http::Request::builder().uri(uri).body(Body::empty()).unwrap();
            req.extensions_mut().insert(ConnectInfo(SocketAddr::from((peer, 40000))));
            let resp = s.app.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{uri}");
            assert_eq!(resp.headers()[axum::http::header::CONTENT_TYPE], media, "{uri}");
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            assert!(bytes.starts_with(magic), "{uri}");
        }
        let (status, _) = send(&s, LAN_PEER, "GET", "/assets/fonts/Missing.woff2", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = send(&s, LAN_PEER, "GET", "/assets/../Cargo.toml", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn new_refuses_an_invalid_deck() {
        let s = server("new", true);
        let config = |deck: Vec<CardId>| serde_json::json!({ "config": {
            "seats": [{ "kind": "Local", "deck": deck }, { "kind": "Bot", "deck": good_deck() }],
            "seed": 1,
        }}).to_string();
        let (status, body) = send(&s, LOOPBACK, "POST", "/new", config(bad_deck())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("seat 0") && body.contains("unknown card id"), "{body}");
        let (status, body) = send(&s, LOOPBACK, "POST", "/new", config(vec![])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, body) = send(&s, LOOPBACK, "POST", "/new", config(good_deck())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// A body `/new` cannot read is refused and the game on the table
    /// stays. It used to be read as no body at all, so the sample match
    /// was dealt over the game with a 200; the Stage sent such a body for
    /// a seed of twenty or more digits (`1e+23` is not a `u64`).
    #[tokio::test]
    async fn new_refuses_a_body_it_cannot_read() {
        let s = server("new-unread", true);
        let config = serde_json::json!({ "config": {
            "seats": [{ "kind": "Local", "deck": good_deck() }, { "kind": "Bot", "deck": good_deck() }],
            "seed": 20261222,
        }}).to_string();
        let (status, body) = send(&s, LOOPBACK, "POST", "/new", config.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, before) = send(&s, LOOPBACK, "GET", "/state", "").await;

        let too_long = config.replace("20261222", "1e+23");
        assert_ne!(too_long, config);
        for unread in [too_long.as_str(), "{\"config\":", "[]", "\"seed\""] {
            let (status, body) = send(&s, LOOPBACK, "POST", "/new", unread.to_string()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{unread}: {body}");
            assert!(body.contains("couldn't read the new game's settings"), "{body}");
            let (_, after) = send(&s, LOOPBACK, "GET", "/state", "").await;
            assert_eq!(after, before, "the game on the table is the one that was there");
        }
        // No body, and a body with nothing asked, still deal the default game.
        for empty in ["", "  \n", "{}"] {
            let (status, body) = send(&s, LOOPBACK, "POST", "/new", empty.to_string()).await;
            assert_eq!(status, StatusCode::OK, "{empty:?}: {body}");
        }
    }

    /// `/import` and `/legality` add counts a player typed. The sums
    /// overflowed on the solo worker's thread, outside any containment:
    /// a debug build lost the worker, and every solo route with it, to
    /// "4294967295 Mountain" and one more. A list also says what was not
    /// read from it.
    #[tokio::test]
    async fn import_and_legality_add_any_counts_and_say_what_was_not_read() {
        let s = server("import", true);
        let list = "4294967295 Mountain\n61 Mountain\nSB: 2 Mountain\nnot a card line\n";
        let (status, body) = send(&s, LOOPBACK, "POST", "/import",
            serde_json::json!({ "text": list }).to_string()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let deck: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(deck["main"][0]["count"], u32::MAX, "{body}");
        assert_eq!(deck["sideboard"][0]["count"], 2, "{body}");
        assert_eq!(deck["skipped"], serde_json::json!(["not a card line"]), "{body}");

        let mountain = deck["main"][0]["info"]["id"].clone();
        let spec = serde_json::json!({ "name": "Sixty", "min_deck": 60, "max_deck": 60,
            "max_sideboard": 15, "max_copies": 4, "banned": [] });
        let (status, body) = send(&s, LOOPBACK, "POST", "/legality", serde_json::json!({
            "main": [[mountain, u32::MAX], [mountain, 61]], "sideboard": [], "spec": spec,
        }).to_string()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let report: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(report["deck_size"], u32::MAX, "{body}");
        assert_eq!(report["legal"], false, "4294967295 and 61 are not 60: {body}");

        let (status, body) = send(&s, LOOPBACK, "GET", "/state", "").await;
        assert_eq!(status, StatusCode::OK, "the solo worker is still there: {body}");
    }

    #[tokio::test]
    async fn lobby_create_and_join_refuse_an_invalid_deck() {
        let s = server("lobby", true);
        let (status, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(bad_deck(), None)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("unknown card id"), "{body}");

        let (status, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let host: serde_json::Value = serde_json::from_str(&body).unwrap();
        let code = host["code"].as_str().unwrap().to_string();

        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(bad_deck(), Some(&code))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("unknown card id"), "{body}");
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(vec![], Some(&code))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        // The refused joins left the seat open.
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&code))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// A seat that has no socket keeps its match by saying it is there
    /// (roadmap A1.5gn). The play screen never reopened a socket it lost, and
    /// with none it sent nothing while its player thought, so the reaper
    /// ended the match a minute into their turn.
    #[tokio::test]
    async fn a_seat_that_says_it_is_there_keeps_its_match() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("arcana-web-http-alive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = build_state(catalog(), dir.join("art"), None, None, None, Some(dir.join("library")));
        let s = Server { app: router(state.clone()), dir };
        let (_, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        let host: serde_json::Value = serde_json::from_str(&body).unwrap();
        let code = host["code"].as_str().unwrap().to_string();
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&code))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let guest: serde_json::Value = serde_json::from_str(&body).unwrap();
        let alive = |seat: u8, who: &serde_json::Value|
            format!("/m/alive?code={code}&seat={seat}&token={}", who["token"].as_str().unwrap());
        // Longer than the silence allowed below, with room for a loaded machine.
        let (quiet, allowed) = (Duration::from_millis(900), Duration::from_millis(600));

        tokio::time::sleep(quiet).await;
        for (seat, who, peer) in [(0, &host, LOOPBACK), (1, &guest, LAN_PEER)] {
            let (status, body) = send(&s, peer, "GET", &alive(seat, who), "").await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        assert!(lock_matches(&state.matches).reap_stale(allowed).is_empty(),
            "both seats said they were there");

        // The guest goes silent; another seat's token does not speak for it.
        tokio::time::sleep(quiet).await;
        let (status, body) = send(&s, LOOPBACK, "GET", &alive(0, &host), "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = send(&s, LAN_PEER, "GET", &alive(1, &host), "").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("not authorized for this seat"), "{body}");
        assert_eq!(lock_matches(&state.matches).reap_stale(allowed), vec![code.clone()],
            "the guest said nothing");
        let (status, body) = send(&s, LOOPBACK, "GET", &alive(0, &host), "").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("no match with that code"), "{body}");
    }

    /// The seed of a duel decides both shuffles and who goes first. It is in
    /// the match's file and in nothing either player is sent.
    #[tokio::test]
    async fn no_player_is_sent_the_seed_of_their_duel() {
        let dir = std::env::temp_dir().join(format!("arcana-web-http-seed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = build_state(catalog(), dir.join("art"), Some(dir.join("matches")), None, None, Some(dir.join("library")));
        let s = Server { app: router(state), dir };
        let mut sent = Vec::new();
        let (_, body) = send(&s, LAN_PEER, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        let host: serde_json::Value = serde_json::from_str(&body).unwrap();
        let code = host["code"].as_str().unwrap().to_string();
        sent.push(body);
        sent.push(send(&s, LAN_PEER, "GET", &format!("/lobby/info?code={code}"), "").await.1);
        let (_, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&code))).await;
        let guest: serde_json::Value = serde_json::from_str(&body).unwrap();
        sent.push(body);
        sent.push(send(&s, LAN_PEER, "GET", &format!("/lobby/info?code={code}"), "").await.1);
        let at = |who: &serde_json::Value| format!("?code={code}&seat={}&token={}", who["seat"], who["token"].as_str().unwrap());
        let mut moved = 0;
        for _ in 0..12 {
            for who in [&host, &guest] {
                let (status, body) = send(&s, LAN_PEER, "GET", &format!("/m/state{}", at(who)), "").await;
                assert_eq!(status, StatusCode::OK, "{body}");
                let legal = serde_json::from_str::<serde_json::Value>(&body).unwrap()["view"]["legal"].as_array().unwrap().len();
                sent.push(body);
                if legal == 0 { continue; }
                sent.push(send(&s, LAN_PEER, "GET", &format!("/m/suggest{}", at(who)), "").await.1);
                let (status, body) = send(&s, LAN_PEER, "POST", &format!("/m/action{}", at(who)), r#"{"index":0}"#).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                sent.push(body);
                moved += 1;
            }
        }
        assert!(moved > 5, "only {moved} moves");
        // The match's own file has it, by which the search below is known to work.
        let file = std::fs::read_to_string(s.dir.join(format!("matches/{code}.json"))).unwrap();
        let seed = serde_json::from_str::<serde_json::Value>(&file).unwrap()["seed"].as_u64().unwrap();
        let forms = [seed.to_string(), (seed as i64).to_string(), format!("{seed:x}"), format!("{seed:016x}")];
        assert!(file.contains(&forms[0]));
        for body in &sent {
            assert!(!body.contains("\"seed\"") && forms.iter().all(|f| !body.contains(f.as_str())), "the seed is in {body}");
        }
    }

    #[tokio::test]
    async fn match_routes_refuse_a_bad_seat_token() {
        let s = server("seat", true);
        let (_, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        let host: serde_json::Value = serde_json::from_str(&body).unwrap();
        let (code, token) = (host["code"].as_str().unwrap(), host["token"].as_str().unwrap());
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(code))).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        let state = |seat: u8, tok: &str, c: &str| format!("/m/state?code={c}&seat={seat}&token={tok}");
        let (status, body) = send(&s, LOOPBACK, "GET", &state(0, token, code), "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        for (uri, why) in [
            (state(0, "not-the-token", code), "not authorized for this seat"),
            (state(1, token, code), "not authorized for this seat"),
            (state(0, token, "ZZZZ"), "no match with that code"),
        ] {
            let (status, body) = send(&s, LAN_PEER, "GET", &uri, "").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert!(body.contains(why), "{uri}: {body}");
        }
        let uri = format!("/m/action?code={code}&seat=0&token=not-the-token");
        let (status, body) = send(&s, LAN_PEER, "POST", &uri, r#"{"index":0}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("not authorized for this seat"), "{body}");
    }

    #[tokio::test]
    async fn deck_store_statuses() {
        let s = server("decks", true);
        let at = |p: &str| format!("/decks/store?profile={p}");
        let (status, body) = send(&s, LAN_PEER, "GET", &at("bad%20id!"), "").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, body) = send(&s, LAN_PEER, "PUT", &at("bad%20id!"), envelope(1, 100)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, body) = send(&s, LAN_PEER, "PUT", &at("http-test-0001"), "{}").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, _) = send(&s, LAN_PEER, "GET", &at("http-test-0001"), "").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, body) = send(&s, LAN_PEER, "PUT", &at("http-test-0001"), envelope(2, 100)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // A stale rev is refused with the stored copy.
        let (status, body) = send(&s, LAN_PEER, "PUT", &at("http-test-0001"), envelope(1, 100)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body, envelope(2, 100));

        // The body limit is the store's own cap (A1.3): exactly the cap is
        // stored, one byte more is refused before it is buffered.
        let cap = arcana_web::deckstore::MAX_STORE_BYTES;
        let (status, body) = send(&s, LAN_PEER, "PUT", &at("http-test-0001"), envelope(3, cap)).await;
        assert_eq!(status, StatusCode::OK, "{}", &body[..body.len().min(200)]);
        let (status, _) = send(&s, LAN_PEER, "PUT", &at("http-test-0001"), envelope(4, cap + 1)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn deck_store_disabled_is_503() {
        let s = server("nodecks", false);
        let at = "/decks/store?profile=http-test-0001";
        let (status, body) = send(&s, LAN_PEER, "GET", at, "").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        let (status, body) = send(&s, LAN_PEER, "PUT", at, envelope(1, 100)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    }

    /// A1.5ci: a suggested play applies through `/play` in a solo duel and
    /// `/m/play` in a networked one. Each game is walked (keep, play a land,
    /// else pass) to the first decision whose suggestions hold a play; the
    /// play's row is posted back and the reply is the new state, and the same
    /// plan posted again is refused. The networked half also holds
    /// `/m/suggest` (A1.5cj).
    #[tokio::test]
    async fn play_routes_apply_a_suggested_play_in_both_modes() {
        use serde_json::Value;
        fn pick(view: &Value) -> usize {
            let legal = view["legal"].as_array().unwrap();
            let label = |i: usize| legal[i]["label"].as_str().unwrap().to_string();
            (0..legal.len()).find(|&i| label(i).starts_with("Play "))
                .or_else(|| (0..legal.len()).find(|&i| label(i) == "Keep this hand" || label(i) == "Pass"))
                .or_else(|| (0..legal.len()).find(|&i| label(i) != "Concede"
                    && label(i) != "Mulligan (draw a new hand)"))
                .unwrap_or(0)
        }
        let s = server("play", true);
        // Solo.
        let (_, body) = send(&s, LOOPBACK, "POST", "/new", r#"{"seed":5}"#).await;
        let mut state: Value = serde_json::from_str(&body).unwrap();
        let mut played = false;
        for _ in 0..400 {
            assert!(state["view"]["game_over"].is_null(), "the solo game ended before a play");
            let (_, lines) = send(&s, LOOPBACK, "GET", "/suggest", "").await;
            let lines: Value = serde_json::from_str(&lines).unwrap();
            if let Some(line) = lines.as_array().unwrap().iter().find(|l| l["plan"].is_array()) {
                let plan = serde_json::json!({ "plan": line["plan"] }).to_string();
                let (status, body) = send(&s, LOOPBACK, "POST", "/play", plan.clone()).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                let after: Value = serde_json::from_str(&body).unwrap();
                assert!(after["view"].is_object());
                let (status, body) = send(&s, LOOPBACK, "POST", "/play", plan).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
                assert!(body.contains("no longer applies"), "{body}");
                played = true;
                break;
            }
            let idx = pick(&state["view"]);
            let (status, body) = send(&s, LOOPBACK, "POST", "/action", format!(r#"{{"index":{idx}}}"#)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            state = serde_json::from_str(&body).unwrap();
        }
        assert!(played, "the solo panel offered a play");

        // Networked: the host on the loopback, the guest a LAN peer.
        let (_, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        let host: Value = serde_json::from_str(&body).unwrap();
        let code = host["code"].as_str().unwrap().to_string();
        let (_, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&code))).await;
        let guest: Value = serde_json::from_str(&body).unwrap();
        let seats = [(LOOPBACK, host["token"].as_str().unwrap().to_string()),
                     (LAN_PEER, guest["token"].as_str().unwrap().to_string())];
        let at = |seat: usize| format!("code={code}&seat={seat}&token={}", seats[seat].1);
        let mut played = false;
        'game: for _ in 0..800 {
            for (seat, &(peer, _)) in seats.iter().enumerate() {
                let (_, body) = send(&s, peer, "GET", &format!("/m/state?{}", at(seat)), "").await;
                let st: Value = serde_json::from_str(&body).unwrap();
                assert!(st["view"]["game_over"].is_null(), "the networked game ended before a play");
                if st["view"]["legal"].as_array().unwrap().is_empty() { continue; }
                let (status, lines) = send(&s, peer, "GET", &format!("/m/suggest?{}", at(seat)), "").await;
                assert_eq!(status, StatusCode::OK, "{lines}");
                let lines: Value = serde_json::from_str(&lines).unwrap();
                if let Some(line) = lines.as_array().unwrap().iter().find(|l| l["plan"].is_array()) {
                    let plan = serde_json::json!({ "plan": line["plan"] }).to_string();
                    let uri = format!("/m/play?{}", at(seat));
                    let (status, body) = send(&s, peer, "POST", &uri, plan.clone()).await;
                    assert_eq!(status, StatusCode::OK, "seat {seat}: {body}");
                    // Refused as stale, or because the seat no longer decides
                    // (its auto-pass may have passed after the cast).
                    let (status, body) = send(&s, peer, "POST", &uri, plan).await;
                    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
                    assert!(body.contains("no longer applies") || body.contains("not your turn"), "{body}");
                    played = true;
                    break 'game;
                }
                let idx = pick(&st["view"]);
                let (status, body) = send(&s, peer, "POST", &format!("/m/action?{}", at(seat)),
                    format!(r#"{{"index":{idx}}}"#)).await;
                assert_eq!(status, StatusCode::OK, "{body}");
            }
        }
        assert!(played, "the networked panel offered a play");
    }

    /// `/autotap` and `/m/autotap` with a `keep` list only offer the ways.
    /// A land that selecting would play at once is still in hand afterwards;
    /// the same request without `keep` plays it. The list is how the page
    /// asks again when the player holds a land back, and it reaches the game
    /// in both modes.
    #[tokio::test]
    async fn asking_with_lands_kept_only_offers_in_both_modes() {
        use serde_json::Value;
        let land = |st: &Value, seat: usize| st["view"]["players"][seat]["hand"].as_array().unwrap().iter()
            .find(|c| c["playable"] == true && c["is_land"] == true).map(|c| c["id"].as_u64().unwrap());
        let holds = |st: &Value, seat: usize, id: u64| st["view"]["players"][seat]["hand"].as_array().unwrap().iter()
            .any(|c| c["id"].as_u64() == Some(id));
        let step = |st: &Value| {
            let legal = st["view"]["legal"].as_array().unwrap();
            legal.iter().position(|a| matches!(a["label"].as_str(), Some("Keep this hand" | "Pass" | "Pass priority"))).unwrap_or(0)
        };
        let s = server("keep", true);
        // Solo.
        let (_, body) = send(&s, LOOPBACK, "POST", "/new", r#"{"seed":5}"#).await;
        let mut state: Value = serde_json::from_str(&body).unwrap();
        let mut asked = false;
        for _ in 0..200 {
            if let Some(id) = land(&state, 0) {
                let (status, body) = send(&s, LOOPBACK, "POST", "/autotap", format!(r#"{{"object_id":{id},"keep":[]}}"#)).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                let offered: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(offered["ways"].as_array().map(Vec::len), Some(1), "{body}");
                assert!(holds(&offered, 0, id), "the land was offered, not played");
                // `with` reaches the game too: nothing helps to pay for a land.
                let (status, body) = send(&s, LOOPBACK, "POST", "/autotap", format!(r#"{{"object_id":{id},"with":[]}}"#)).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
                let (status, body) = send(&s, LOOPBACK, "POST", "/autotap", format!(r#"{{"object_id":{id}}}"#)).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                let played: Value = serde_json::from_str(&body).unwrap();
                assert!(!holds(&played, 0, id), "without the list it is played");
                asked = true;
                break;
            }
            let (status, body) = send(&s, LOOPBACK, "POST", "/action", format!(r#"{{"index":{}}}"#, step(&state))).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            state = serde_json::from_str(&body).unwrap();
        }
        assert!(asked, "the solo game came to a land to play");

        // Networked: the host on the loopback, the guest a LAN peer.
        let (_, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        let host: Value = serde_json::from_str(&body).unwrap();
        let code = host["code"].as_str().unwrap().to_string();
        let (_, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&code))).await;
        let guest: Value = serde_json::from_str(&body).unwrap();
        let seats = [(LOOPBACK, host["token"].as_str().unwrap().to_string()),
                     (LAN_PEER, guest["token"].as_str().unwrap().to_string())];
        let at = |seat: usize| format!("code={code}&seat={seat}&token={}", seats[seat].1);
        let mut asked = false;
        'game: for _ in 0..400 {
            for (seat, &(peer, _)) in seats.iter().enumerate() {
                let (_, body) = send(&s, peer, "GET", &format!("/m/state?{}", at(seat)), "").await;
                let st: Value = serde_json::from_str(&body).unwrap();
                if st["view"]["legal"].as_array().unwrap().is_empty() { continue; }
                if let Some(id) = land(&st, seat) {
                    let uri = format!("/m/autotap?{}", at(seat));
                    let (status, body) = send(&s, peer, "POST", &uri, format!(r#"{{"object_id":{id},"keep":[]}}"#)).await;
                    assert_eq!(status, StatusCode::OK, "seat {seat}: {body}");
                    let offered: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(offered["ways"].as_array().map(Vec::len), Some(1), "{body}");
                    assert!(holds(&offered, seat, id), "seat {seat}: the land was offered, not played");
                    let (status, body) = send(&s, peer, "POST", &uri, format!(r#"{{"object_id":{id},"with":[]}}"#)).await;
                    assert_eq!(status, StatusCode::BAD_REQUEST, "seat {seat}: {body}");
                    asked = true;
                    break 'game;
                }
                let (status, body) = send(&s, peer, "POST", &format!("/m/action?{}", at(seat)),
                    format!(r#"{{"index":{}}}"#, step(&st))).await;
                assert_eq!(status, StatusCode::OK, "{body}");
            }
        }
        assert!(asked, "the networked game came to a land to play");
    }

    /// A1.5cj: `/m/suggest` ranks a deciding seat's choice, at both budgets.
    /// Its query flattened `MatchRef`, which reaches the query parser as
    /// strings, so `seat` never parsed and every request since the route
    /// landed was a 400, which the client reads as no lines.
    #[tokio::test]
    async fn match_suggest_ranks_a_deciding_seats_choice() {
        use serde_json::Value;
        let s = server("suggest", true);
        let (_, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        let host: Value = serde_json::from_str(&body).unwrap();
        let code = host["code"].as_str().unwrap().to_string();
        let (_, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&code))).await;
        let guest: Value = serde_json::from_str(&body).unwrap();
        let seats = [(LOOPBACK, host["token"].as_str().unwrap().to_string()),
                     (LAN_PEER, guest["token"].as_str().unwrap().to_string())];
        let at = |seat: usize| format!("code={code}&seat={seat}&token={}", seats[seat].1);
        let mut ranked = 0;
        for (seat, &(peer, _)) in seats.iter().enumerate() {
            let (_, body) = send(&s, peer, "GET", &format!("/m/state?{}", at(seat)), "").await;
            let st: Value = serde_json::from_str(&body).unwrap();
            if st["view"]["legal"].as_array().unwrap().len() < 2 { continue; }
            for deep in ["", "&deep=true"] {
                let (status, lines) =
                    send(&s, peer, "GET", &format!("/m/suggest?{}{deep}", at(seat)), "").await;
                assert_eq!(status, StatusCode::OK, "seat {seat}{deep}: {lines}");
                let lines: Value = serde_json::from_str(&lines).unwrap();
                assert!(!lines.as_array().unwrap().is_empty(), "seat {seat}{deep}: no lines");
            }
            ranked += 1;
        }
        assert!(ranked > 0, "a seat had a choice to rank");
    }

    /// Keep the hand, then concede as soon as the game offers it.
    async fn concede(s: &Server) -> serde_json::Value {
        let (_, body) = send(s, LOOPBACK, "POST", "/new", r#"{"seed":5}"#).await;
        let mut state: serde_json::Value = serde_json::from_str(&body).unwrap();
        for _ in 0..50 {
            if !state["view"]["game_over"].is_null() { return state; }
            let legal = state["view"]["legal"].as_array().unwrap();
            let i = legal.iter().position(|a| a["label"] == "Concede").unwrap_or(0);
            let (status, body) = send(s, LOOPBACK, "POST", "/action", format!(r#"{{"index":{i}}}"#)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            state = serde_json::from_str(&body).unwrap();
        }
        panic!("no game over");
    }

    /// The reply that ends a solo game names the saved game, which can then be
    /// listed, opened and deleted.
    #[tokio::test]
    async fn a_finished_solo_game_can_be_opened_and_deleted() {
        let s = server("games", true);
        let end = concede(&s).await;
        let id = end["saved"]["id"].as_str().expect("saved").to_string();
        let (status, body) = send(&s, LOOPBACK, "GET", "/games/store", "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let list: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(list["keeping"], true);
        assert_eq!(list["games"][0]["id"], id.as_str());
        assert_eq!(list["games"][0]["reason"], "conceded");
        assert_eq!(list["games"][0]["winner"], 1);
        let uri = format!("/games/store/{id}");
        let (status, body) = send(&s, LOOPBACK, "GET", &uri, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let game: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(game["game"]["moves"].as_array().unwrap().last().unwrap()["kind"], "concede");
        let (status, _) = send(&s, LOOPBACK, "DELETE", &uri, "").await;
        assert_eq!(status, StatusCode::OK);
        for method in ["GET", "DELETE"] {
            let (status, body) = send(&s, LOOPBACK, method, &uri, "").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}: {body}");
        }
    }

    /// A saved game's review is made without being asked for and read when
    /// it is ready, and the game is put back on the table before a move.
    #[tokio::test]
    async fn a_saved_game_is_reviewed_and_played_on() {
        use serde_json::Value;
        let s = server("review", true);
        let end = concede(&s).await;
        let id = end["saved"]["id"].as_str().expect("saved").to_string();
        let uri = format!("/games/store/{id}");
        let (_, body) = send(&s, LOOPBACK, "GET", &uri, "").await;
        let game: Value = serde_json::from_str(&body).unwrap();
        let moves = game["game"]["moves"].as_array().unwrap().len();

        let mut review = Value::Null;
        for _ in 0..600 {
            let (status, body) = send(&s, LOOPBACK, "GET", &format!("{uri}/review"), "").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            review = serde_json::from_str(&body).unwrap();
            if review["state"] == "ready" { break; }
            assert!(review["state"] == "queued" || review["state"] == "scoring", "{body}");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(review["state"], "ready", "{review}");
        assert_eq!(review["review"]["seat"], 0);
        assert!(review["review"]["cannot"].is_null(), "{review}");
        assert!(review["review"]["points"].is_array());

        // The other seat's choices are scored when that is asked for.
        let theirs = format!("{uri}/review/opponent");
        let (status, body) = send(&s, LOOPBACK, "GET", &theirs, "").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, r#"{"state":"unasked"}"#));
        let (status, body) = send(&s, LOOPBACK, "POST", &theirs, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut review: Value = serde_json::from_str(&body).unwrap();
        for _ in 0..600 {
            if review["state"] == "ready" { break; }
            assert!(review["state"] == "queued" || review["state"] == "scoring", "{review}");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let (_, body) = send(&s, LOOPBACK, "GET", &theirs, "").await;
            review = serde_json::from_str(&body).unwrap();
        }
        assert_eq!((&review["state"], &review["review"]["seat"]), (&Value::from("ready"), &Value::from(1)), "{review}");
        assert!(review["review"]["cannot"].is_null(), "{review}");

        // Before the last move, the concession: the game is on again.
        let on = format!("{uri}/play-on");
        let (status, body) = send(&s, LOOPBACK, "POST", &on, format!(r#"{{"move":{}}}"#, moves - 1)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, r#"{"playing":true}"#));
        let (_, body) = send(&s, LOOPBACK, "GET", "/state", "").await;
        let state: Value = serde_json::from_str(&body).unwrap();
        assert!(state["view"]["game_over"].is_null(), "{body}");
        assert!(state["view"]["legal"].as_array().unwrap().iter().any(|a| a["label"] == "Concede"));
        // There is nothing to play on from the end, or in a game not kept.
        let (status, body) = send(&s, LOOPBACK, "POST", &on, format!(r#"{{"move":{moves}}}"#)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        for (method, uri, body) in [("GET", "/games/store/1-1/review", ""), ("POST", "/games/store/1-1/play-on", r#"{"move":0}"#),
                                    ("GET", "/games/store/1-1/review/opponent", ""), ("POST", "/games/store/1-1/review/opponent", "")] {
            let (status, body) = send(&s, LOOPBACK, method, uri, body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
        }
        // A review goes with its game.
        let (status, _) = send(&s, LOOPBACK, "DELETE", &uri, "").await;
        assert_eq!(status, StatusCode::OK);
        for (method, uri) in [("GET", format!("{uri}/review")), ("GET", theirs.clone()), ("POST", theirs.clone())] {
            let (status, body) = send(&s, LOOPBACK, method, &uri, "").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
        }
    }

    /// The library's folder is listed, a list in it is opened by its id, and
    /// two of its lists are put on the table against each other.
    #[tokio::test]
    async fn the_library_is_listed_and_its_lists_are_played() {
        use serde_json::Value;
        let s = server("library", true);
        let shelf = s.dir.join("library");
        for (path, text) in [
            ("PI/red.txt", "About\nName Mono-Red Burn\n\nDeck\n20 Mountain\n4 Shock\n4 Goblin Guide\n\nSideboard\n2 No Such Card\n"),
            ("PI/short.txt", "About\nName Short Stack\n\nDeck\n20 Forest\n4 Llanowar Elves\n3 No Such Card\n"),
            ("MO/elves.txt", "About\nName Elves\n\nDeck\n20 Forest\n4 Llanowar Elves\n4 Elvish Mystic\n"),
        ] {
            std::fs::create_dir_all(shelf.join(path).parent().unwrap()).unwrap();
            std::fs::write(shelf.join(path), text).unwrap();
        }
        let get = |uri: &'static str| send(&s, LOOPBACK, "GET", uri, "");
        let (status, body) = get("/library/store").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let found: Value = serde_json::from_str(&body).unwrap();
        let names = |v: &Value| v["decks"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(&found), ["Mono-Red Burn", "Elves"], "only the lists that can be played");
        assert_eq!(found["groups"][0], serde_json::json!({ "key": "PI", "name": "Pioneer", "lists": 2, "ready": 1 }));
        let (_, body) = get("/library/store?all=true&group=PI&q=stack").await;
        assert_eq!(names(&serde_json::from_str(&body).unwrap()), ["Short Stack"]);

        /// A list and its maindeck as card ids.
        async fn open(s: &Server, uri: &str) -> (Value, Vec<u64>) {
            let (status, body) = send(s, LOOPBACK, "GET", uri, "").await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            let v: Value = serde_json::from_str(&body).unwrap();
            let ids: Vec<u64> = v["list"]["main"].as_array().unwrap().iter()
                .flat_map(|e| std::iter::repeat_n(e["info"]["id"].as_u64().unwrap(), e["count"].as_u64().unwrap() as usize)).collect();
            (v, ids)
        }
        let (burn, red) = open(&s, "/library/store/deck?id=PI/red").await;
        assert_eq!((burn["deck"]["missing"].as_u64(), burn["deck"]["missing_sideboard"].as_u64(), red.len()), (Some(0), Some(2), 28));
        assert_eq!(burn["list"]["unresolved_sideboard"], serde_json::json!([["No Such Card", 2]]));
        let (drawn, green) = open(&s, "/library/store/random?group=MO").await;
        assert_eq!(drawn["deck"]["name"], "Elves");
        for uri in ["/library/store/deck?id=PI/none", "/library/store/deck?id=../decks", "/library/store/deck", "/library/store/random?group=VI"] {
            let (status, body) = get(uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
        }

        // Any list against any list: the bot takes the other one.
        let config = serde_json::json!({ "config": {
            "seats": [ { "kind": "Local", "profile": { "name": "Robin" }, "deck": red },
                       { "kind": "Bot", "profile": { "name": "Elves" }, "deck": green, "difficulty": "Easy" } ],
            "first_player": { "kind": "Seat", "index": 0 }, "seed": 3 } });
        let (status, body) = send(&s, LOOPBACK, "POST", "/new", config.to_string()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let state: Value = serde_json::from_str(&body).unwrap();
        assert!(state["view"]["game_over"].is_null(), "{body}");
        let hand: Vec<&str> = state["view"]["players"][0]["hand"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert!(hand.len() == 7 && hand.iter().all(|n| ["Mountain", "Shock", "Goblin Guide"].contains(n)), "{hand:?}");

        // The page is anyone's; the lists are files on the host's disk.
        let (status, body) = send(&s, LAN_PEER, "GET", "/decks?view=library", "").await;
        assert!(status == StatusCode::OK && body.contains("id=\"see-library\""), "{status}");
        for uri in ["/library/store", "/library/store/deck?id=PI/red", "/library/store/random"] {
            let (status, body) = send(&s, LAN_PEER, "GET", uri, "").await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
        }
    }

    /// An import says which names it could not find, and which of them stood
    /// in the sideboard.
    #[tokio::test]
    async fn an_import_tells_the_sideboards_missing_cards_apart() {
        let s = server("import", true);
        let text = "Deck\n4 Shock\n3 No Such Card\n20 Mountain\n\nSideboard\n1 No Such Card\n2 Another Missing\n";
        let (status, body) = send(&s, LOOPBACK, "POST", "/import", serde_json::json!({ "text": text }).to_string()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let d: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(d["unresolved"], serde_json::json!([["No Such Card", 4], ["Another Missing", 2]]));
        assert_eq!(d["unresolved_sideboard"], serde_json::json!([["No Such Card", 1], ["Another Missing", 2]]));
        assert_eq!(d["main"].as_array().unwrap().iter().map(|e| e["count"].as_u64().unwrap()).sum::<u64>(), 24);
    }

    #[tokio::test]
    async fn a_server_told_to_keep_no_games_keeps_none() {
        let s = server_keeping("nogames", true, false);
        let end = concede(&s).await;
        assert!(end.get("saved").is_none(), "{}", end["saved"]);
        let (status, body) = send(&s, LOOPBACK, "GET", "/games/store", "").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, r#"{"keeping":false,"games":[],"unreadable":0}"#));
        let (status, body) = send(&s, LOOPBACK, "GET", "/records/store", "").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, r#"{"keeping":false,"rows":[],"unreadable":0}"#));
    }

    /// A finished game gives each of its decks a row, and a list's odds are
    /// asked for by the key its rows carry.
    #[tokio::test]
    async fn a_kept_game_gives_its_decks_a_record() {
        let s = server("records", true);
        let (status, body) = send(&s, LOOPBACK, "GET", "/records/store", "").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, r#"{"keeping":true,"rows":[],"unreadable":0}"#));
        let end = concede(&s).await;
        let id = end["saved"]["id"].as_str().expect("saved").to_string();
        let (status, body) = send(&s, LOOPBACK, "GET", "/records/store", "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let got: serde_json::Value = serde_json::from_str(&body).unwrap();
        let rows = got["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "{body}");
        let (me, bot) = (&rows[0], &rows[1]);
        assert_eq!((&me["game"], &me["seat"], &me["human"], &me["won"]),
                   (&serde_json::json!(id), &serde_json::json!(0), &serde_json::json!(true), &serde_json::json!(false)));
        assert_eq!((&bot["human"], &bot["won"], &bot["reason"]),
                   (&serde_json::json!(false), &serde_json::json!(true), &serde_json::json!("conceded")));
        assert!(bot["difficulty"].is_string(), "{bot}");
        assert_eq!(me["on_play"].as_bool(), bot["on_play"].as_bool().map(|b| !b));
        assert_eq!(me["opening_hand"].as_array().unwrap().len(), 7);
        assert_eq!(me["land_odds"].as_array().unwrap().len(), 4);
        assert_eq!((&me["opp_deck"], &me["deck"]), (&bot["deck"], &bot["opp_deck"]));
        let key = me["deck"].as_str().unwrap();
        assert_eq!(key.len(), 16);

        let (status, body) = send(&s, LOOPBACK, "GET", &format!("/records/store/deck?key={key}"), "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let odds: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(odds["list"].as_array().unwrap().iter().map(|e| e[1].as_u64().unwrap()).sum::<u64>(),
                   odds["cards"].as_u64().unwrap());
        assert!(odds["lands"].as_u64().unwrap() > 0 && odds["land_by_turn"].as_array().unwrap().len() == 4, "{body}");
        for uri in ["/records/store/deck?key=0000000000000000", "/records/store/deck"] {
            let (status, body) = send(&s, LOOPBACK, "GET", uri, "").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
        }
        // The page is open; a row holds both hands, so the rows are the host's.
        let (status, body) = send(&s, LAN_PEER, "GET", "/analysis", "").await;
        assert!(status == StatusCode::OK && body.contains("<title>Arcana — Analysis</title>"), "{status}");
        for uri in ["/records/store", "/records/store/deck?key=0000000000000000"] {
            let (status, body) = send(&s, LAN_PEER, "GET", uri, "").await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
        }
        // Deleting the game takes its rows with it.
        let (status, _) = send(&s, LOOPBACK, "DELETE", &format!("/games/store/{id}"), "").await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = send(&s, LOOPBACK, "GET", "/records/store", "").await;
        assert_eq!(body, r#"{"keeping":true,"rows":[],"unreadable":0}"#);
    }

    #[tokio::test]
    async fn solo_routes_admit_loopback_and_refuse_a_lan_peer() {
        let s = server("guard", true);
        let (status, body) = send(&s, LOOPBACK, "GET", "/state", "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = send(&s, LAN_PEER, "GET", "/state", "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = send(&s, LAN_PEER, "POST", "/new", "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = send(&s, LAN_PEER, "POST", "/art/warm-all", "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        // A saved game holds both hands.
        for (method, uri) in [("GET", "/lobby/unrestored"), ("GET", "/games/store"), ("GET", "/games/store/1-1"), ("DELETE", "/games/store/1-1"),
                              ("GET", "/games/store/1-1/review"), ("POST", "/games/store/1-1/play-on"),
                              ("GET", "/games/store/1-1/review/opponent"), ("POST", "/games/store/1-1/review/opponent")] {
            let (status, body) = send(&s, LAN_PEER, method, uri, "").await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {body}");
        }
        // The networked routes stay open to the LAN peer.
        let (status, body) = send(&s, LAN_PEER, "GET", "/lobby/info?code=ZZZZ", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    /// A match file startup could not take up: the host machine is told which
    /// and why, and a player who asks after the code that it was not restored.
    #[tokio::test]
    async fn a_match_that_was_not_restored_is_reported_to_the_host() {
        use serde_json::Value;
        let dir = std::env::temp_dir().join(format!("arcana-web-http-unrestored-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let matches = dir.join("matches");
        std::fs::create_dir_all(&matches).unwrap();
        std::fs::write(matches.join("TRNW.json"), "{ torn").unwrap();
        let app = router(build_state(catalog(), dir.join("art"), Some(matches.clone()), None, None, None));
        let s = Server { app, dir };
        let (status, body) = send(&s, LOOPBACK, "GET", "/lobby/unrestored", "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let lost: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(lost.as_array().unwrap().len(), 1);
        assert_eq!(lost[0]["code"], "TRNW");
        assert_eq!(lost[0]["file"], matches.join("TRNW.json").to_str().unwrap());
        assert!(lost[0]["why"].as_str().unwrap().starts_with("its file is not a match"), "{body}");
        for uri in ["/lobby/info?code=TRNW", "/m/state?code=TRNW&seat=0&token=x"] {
            let (status, body) = send(&s, LAN_PEER, "GET", uri, "").await;
            assert!(!status.is_success() && body.contains("could not restore this match"), "{uri}: {body}");
            assert!(!body.contains("not a match") && !body.contains("TRNW.json"), "a player is not told more: {body}");
        }
        assert!(matches.join("TRNW.json").exists());
    }
    /// What a page exports, `/import` reads back: the same name, main deck
    /// and sideboard, for a deck of every card there is.
    #[tokio::test]
    async fn an_exported_deck_imports_with_its_name_and_both_parts() {
        let s = server("export", false);
        // Every card by its own name, once each, a few copies apiece. One is
        // left out: the reader takes the "(Used)" of "Hazmat Suit (Used)" for
        // a set code and looks for "Hazmat Suit". That is the reader's to
        // mend (`parse_deck_text`), and this test is of the writer.
        let cards: Vec<(String, u32)> = all_card_names(catalog()).into_iter()
            .filter(|n| n != "Hazmat Suit (Used)")
            .zip((1..=4).cycle()).collect();
        assert!(cards.len() > 1000, "{} cards", cards.len());
        let (main, side) = cards.split_at(cards.len() / 2);
        for (name, main, side) in [("Every Card — a list (v2)", main, side), ("Main only", main, &[][..]),
                                   ("", &[][..], side)] {
            let asked = serde_json::json!({ "name": name, "main": main, "sideboard": side }).to_string();
            let (status, body) = send(&s, LAN_PEER, "POST", "/export", asked).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let text = serde_json::from_str::<serde_json::Value>(&body).unwrap()["text"].as_str().unwrap().to_string();
            let (status, body) = send(&s, LAN_PEER, "POST", "/import", serde_json::json!({ "text": text }).to_string()).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let back: serde_json::Value = serde_json::from_str(&body).unwrap();
            let part = |key: &str| -> Vec<(String, u32)> { back[key].as_array().unwrap().iter()
                .map(|e| (e["info"]["name"].as_str().unwrap().to_string(), e["count"].as_u64().unwrap() as u32)).collect() };
            assert_eq!(back["name"], name);
            assert_eq!(back["unresolved"], serde_json::json!([]), "names that did not come back");
            assert_eq!(back["skipped"], serde_json::json!([]), "lines that did not come back");
            assert!(part("main") == main, "{name}: the main deck came back changed");
            assert!(part("sideboard") == side, "{name}: the sideboard came back changed");
        }
        let (status, body) = send(&s, LAN_PEER, "POST", "/export", "{").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    // ---- what a guest on the network is held to (the `/lobby/*` and `/m/*` routes) ----

    /// A server and its state, with a duel on it: the two seats' queries.
    async fn duel(tag: &str) -> (Server, AppState, [String; 2]) {
        let dir = std::env::temp_dir().join(format!("arcana-web-http-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = build_state(catalog(), dir.join("art"), None, None, None, Some(dir.join("library")));
        let s = Server { app: router(state.clone()), dir };
        let (_, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        let host: serde_json::Value = serde_json::from_str(&body).unwrap();
        let code = host["code"].as_str().unwrap().to_string();
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&code))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let guest: serde_json::Value = serde_json::from_str(&body).unwrap();
        let at = |seat: u8, who: &serde_json::Value|
            format!("?code={code}&seat={seat}&token={}", who["token"].as_str().unwrap());
        let seats = [at(0, &host), at(1, &guest)];
        (s, state, seats)
    }

    /// The lobby and a seat's routes read [`DUEL_BODY_BYTES`] and no more.
    #[tokio::test]
    async fn a_duel_route_reads_a_body_up_to_its_limit() {
        let (s, _, [host, _]) = duel("duel-body").await;
        for uri in ["/lobby/create".to_string(), "/lobby/join".to_string(), format!("/m/action{host}"),
                    format!("/m/play{host}"), format!("/m/combat{host}")] {
            let (status, body) = send(&s, LAN_PEER, "POST", &uri, " ".repeat(DUEL_BODY_BYTES + 1)).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{uri}: {body}");
            // At the limit it is read, and refused for what it says.
            let (status, body) = send(&s, LAN_PEER, "POST", &uri, " ".repeat(DUEL_BODY_BYTES)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert!(body.contains("invalid /"), "{uri}: {body}");
        }
        // The longest body a page sends is well inside it.
        let longest = serde_json::json!({
            "deck": vec![CardId::MAX; arcana_web::MAX_DECK_SIZE],
            "profile": { "name": "é".repeat(arcana_web::matchmaking::MAX_NAME_CHARS) },
            "identity": { "name": "é".repeat(80), "archetype": "é".repeat(80), "colors": 31, "portrait": CardId::MAX },
        }).to_string();
        assert!(longest.len() * 8 < DUEL_BODY_BYTES, "{} bytes", longest.len());
    }

    /// An address on the network opens [`MAX_MATCHES_PER_ADDRESS`] lobbies
    /// and is refused the next, with 429; the host machine is not counted.
    ///
    /// [`MAX_MATCHES_PER_ADDRESS`]: arcana_web::matchmaking::MAX_MATCHES_PER_ADDRESS
    #[tokio::test]
    async fn a_guest_is_refused_a_lobby_past_its_share() {
        use arcana_web::matchmaking::MAX_MATCHES_PER_ADDRESS;
        let s = server("lobby-share", false);
        let mut first = None;
        for _ in 0..MAX_MATCHES_PER_ADDRESS {
            let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            first.get_or_insert(serde_json::from_str::<serde_json::Value>(&body).unwrap());
        }
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert!(body.contains("this address already has a seat in 4 matches"), "{body}");
        // The host machine opens as many as it likes, and the guest may not join them.
        let mut hosted = String::new();
        for _ in 0..MAX_MATCHES_PER_ADDRESS + 1 {
            let (status, body) = send(&s, LOOPBACK, "POST", "/lobby/create", lobby_body(good_deck(), None)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            hosted = serde_json::from_str::<serde_json::Value>(&body).unwrap()["code"].as_str().unwrap().to_string();
        }
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&hosted))).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        // Leaving one makes room.
        let first = first.unwrap();
        let leave = format!("/m/leave?code={}&seat=0&token={}", first["code"].as_str().unwrap(), first["token"].as_str().unwrap());
        let (status, body) = send(&s, LAN_PEER, "POST", &leave, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = send(&s, LAN_PEER, "POST", "/lobby/join", lobby_body(good_deck(), Some(&hosted))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// A name too long to keep is refused with what is wrong with it.
    #[tokio::test]
    async fn a_lobby_refuses_a_name_too_long_to_keep() {
        let s = server("lobby-names", false);
        let body = serde_json::json!({ "deck": good_deck(), "profile": { "name": "n".repeat(81) } }).to_string();
        let (status, said) = send(&s, LAN_PEER, "POST", "/lobby/create", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        assert!(said.contains("a player's name may have at most 80 characters; got 81"), "{said}");
    }

    /// A seat waits for [`SEAT_SUGGESTIONS`] suggestions and is refused one
    /// more; the other seat is not held to what it asked.
    #[tokio::test]
    async fn a_seat_is_refused_a_suggestion_past_its_share() {
        let (s, state, [host, guest]) = duel("suggest-seat").await;
        let code = host[6..10].to_string();
        let waiting: Vec<_> = (0..SEAT_SUGGESTIONS)
            .map(|_| state.suggesting.take(&code, 0, SEAT_SUGGESTIONS).expect("a place")).collect();
        for deep in ["", "&deep=true"] {
            let (status, body) = send(&s, LOOPBACK, "GET", &format!("/m/suggest{host}{deep}"), "").await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
            assert!(body.contains("this seat is already waiting for 2 suggestions"), "{body}");
        }
        let (status, body) = send(&s, LAN_PEER, "GET", &format!("/m/suggest{guest}"), "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        drop(waiting);
        let (status, body) = send(&s, LOOPBACK, "GET", &format!("/m/suggest{host}&deep=true"), "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Answered, the places are given back: the seat can ask as often again.
        for _ in 0..SEAT_SUGGESTIONS + 1 {
            let (status, body) = send(&s, LOOPBACK, "GET", &format!("/m/suggest{host}"), "").await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        assert!(state.suggesting.0.lock().unwrap().is_empty(), "no place is still taken");
    }

    /// [`SUGGESTIONS_AT_ONCE`] duels have suggestions worked out at a time:
    /// one more waits its turn, and is answered when a turn comes free.
    #[tokio::test]
    async fn suggestions_take_turns_across_duels() {
        use std::time::Duration;
        let (s, state, [host, _]) = duel("suggest-turns").await;
        let busy = state.thinking.clone().acquire_many_owned(SUGGESTIONS_AT_ONCE as u32).await.unwrap();
        let uri = format!("/m/suggest{host}&deep=true");
        let asked = tokio::spawn({
            let (app, uri) = (s.app.clone(), uri.clone());
            async move {
                let mut req = axum::http::Request::builder().uri(uri).body(Body::empty()).unwrap();
                req.extensions_mut().insert(ConnectInfo(SocketAddr::from((LOOPBACK, 40000))));
                app.oneshot(req).await.unwrap().status()
            }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!asked.is_finished(), "answered while every turn was taken");
        assert_eq!(state.thinking.available_permits(), 0);
        drop(busy);
        let status = tokio::time::timeout(Duration::from_secs(120), asked).await.expect("answered once a turn was free").unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(state.thinking.available_permits(), SUGGESTIONS_AT_ONCE, "the turn was given back");
    }

    /// Ask the server at `addr` for a socket on a seat: the connection, and
    /// what was answered up to the end of the headers.
    async fn ask_socket(addr: SocketAddr, at: &str) -> (tokio::net::TcpStream, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        tcp.write_all(format!(
            "GET /m/ws{at} HTTP/1.1\r\nHost: arcana\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(tcp.read_u8().await.expect("an answer"));
        }
        (tcp, String::from_utf8_lossy(&head).into_owned())
    }

    /// A text message of `len` bytes, as a client frames it.
    fn client_frame(len: u16) -> Vec<u8> {
        let mut frame = vec![0x81, 0x80 | 126];
        frame.extend(len.to_be_bytes());
        frame.extend([0u8; 4]); // the mask: zeros leave the payload as it is
        frame.extend(std::iter::repeat_n(b'x', len as usize));
        frame
    }

    /// A seat opens [`SEAT_SOCKETS`] sockets and is refused the next, with
    /// 429, until one is closed; and a socket whose client sends more than
    /// [`SOCKET_MESSAGE_BYTES`] in a message is closed.
    #[tokio::test]
    async fn a_seat_is_refused_a_socket_past_its_share() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (_s, state, [host, guest]) = duel("sockets").await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn({
            let app = router(state.clone());
            async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() }
        });
        let mut open = Vec::new();
        for _ in 0..SEAT_SOCKETS {
            let (tcp, head) = ask_socket(addr, &host).await;
            assert!(head.starts_with("HTTP/1.1 101"), "{head}");
            open.push(tcp);
        }
        let refused = || async {
            let (mut tcp, head) = ask_socket(addr, &host).await;
            if !head.starts_with("HTTP/1.1 429") { return Err(head); }
            let len = head.lines().find_map(|l| l.strip_prefix("content-length: ")).expect("a length").parse().unwrap();
            let mut body = vec![0u8; len];
            tcp.read_exact(&mut body).await.unwrap();
            Ok(String::from_utf8_lossy(&body).into_owned())
        };
        let said = refused().await.expect("a fifth socket is refused");
        assert!(said.contains("this seat already has 4 sockets open, the most allowed"), "{said}");
        // The other seat has its own, and a request that is not the seat's takes none of them.
        let (_theirs, head) = ask_socket(addr, &guest).await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        let (_wrong, head) = ask_socket(addr, &format!("{}x", host)).await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        // A message within the limit is read and the socket stays open...
        open[0].write_all(&client_frame(SOCKET_MESSAGE_BYTES as u16)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        refused().await.expect("all four are still open");
        // ...and one past it closes the socket, which gives its place back.
        let mut big = open.remove(0);
        big.write_all(&client_frame(SOCKET_MESSAGE_BYTES as u16 + 1)).await.unwrap();
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), big.read_to_end(&mut rest)).await
            .expect("the server closes a socket that sent too much").ok();
        let mut reopened = None;
        for _ in 0..50 {
            let (tcp, head) = ask_socket(addr, &host).await;
            if head.starts_with("HTTP/1.1 101") { reopened = Some(tcp); break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(reopened.is_some(), "a closed socket gave its place back");
        refused().await.expect("and the seat is at its share again");
        assert_eq!(state.sockets.0.lock().unwrap().values().sum::<usize>(), SEAT_SOCKETS + 1, "four of the host's and the guest's one");
    }

    /// A raw client on an open socket that reads what the server sends and,
    /// while `answers` is set, answers each ping as a browser does. It ends
    /// when the server closes the connection.
    fn raw_client(mut tcp: tokio::net::TcpStream, answers: Arc<std::sync::atomic::AtomicBool>) -> tokio::task::JoinHandle<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tokio::spawn(async move {
            loop {
                let mut head = [0u8; 2];
                if tcp.read_exact(&mut head).await.is_err() { return; }
                let len = match head[1] & 0x7f {
                    126 => match tcp.read_u16().await { Ok(n) => n as u64, Err(_) => return },
                    127 => match tcp.read_u64().await { Ok(n) => n, Err(_) => return },
                    n => n as u64,
                };
                let mut payload = vec![0u8; len as usize];
                if tcp.read_exact(&mut payload).await.is_err() { return; }
                let ping = head[0] & 0x0f == 0x9;
                if ping && answers.load(std::sync::atomic::Ordering::SeqCst) {
                    // A pong with the ping's payload, masked with zeros.
                    let mut pong = vec![0x8a, 0x80 | payload.len() as u8, 0, 0, 0, 0];
                    pong.extend(&payload);
                    if tcp.write_all(&pong).await.is_err() { return; }
                }
            }
        })
    }

    /// A socket whose client is gone without closing it (its network
    /// dropped) is closed at the keepalive after the one it did not answer:
    /// its place comes back and its seat goes stale. One that answers stays.
    #[tokio::test]
    async fn a_socket_whose_client_stopped_answering_is_closed() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        let (_s, state, [host, guest]) = duel("half-open").await;
        let code = host[6..10].to_string();
        let period = Duration::from_millis(150);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn({
            let app = router(AppState { socket_keepalive: period, ..state.clone() });
            async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() }
        });
        let open = |seat: PlayerId| state.sockets.0.lock().unwrap().get(&(code.clone(), seat)).copied().unwrap_or(0);
        let mut clients = Vec::new();
        for at in [&host, &guest] {
            let (tcp, head) = ask_socket(addr, at).await;
            assert!(head.starts_with("HTTP/1.1 101"), "{head}");
            let answers = Arc::new(AtomicBool::new(true));
            clients.push((raw_client(tcp, answers.clone()), answers));
        }
        // A second socket on the host's seat, whose client never answers.
        let (silent, head) = ask_socket(addr, &host).await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        assert_eq!((open(0), open(1)), (2, 1));

        // Many keepalives on: the silent one is closed and its place is back;
        // the two that answer are open, and both seats have been seen.
        tokio::time::sleep(period * 8).await;
        assert_eq!((open(0), open(1)), (1, 1), "the socket that never answered was closed, the others were not");
        assert!(clients.iter().all(|(task, _)| !task.is_finished()), "a client that answers keeps its socket");
        assert!(lock_matches(&state.matches).reap_stale(period * 4).is_empty(), "both seats are seen");

        // The guest's client stops answering, its connection still open: the
        // socket is closed, and nothing speaks for the seat any more.
        clients[1].1.store(false, Ordering::SeqCst);
        tokio::time::timeout(period * 20, &mut clients[1].0).await.expect("the server closed the guest's socket").unwrap();
        assert_eq!((open(0), open(1)), (1, 0), "the guest's place came back");
        tokio::time::sleep(period * 8).await;
        assert!(!clients[0].0.is_finished(), "the host's socket is still open");
        assert_eq!(lock_matches(&state.matches).reap_stale(period * 4), vec![code.clone()], "the guest's seat went stale");
        drop(silent);
    }
}
