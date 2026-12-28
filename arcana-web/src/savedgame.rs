// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Finished games, kept on disk so they can be looked at again.
//!
//! A game's seed and moves rebuild it only on the engine that played it: a rule
//! or card fix sends the same moves somewhere else. So a saved game holds what
//! each position looked like and what each move was called, as plain data that
//! any later build can show, and beside them the seed and moves, for a build
//! that can still replay them.
//!
//! The positions are not collected during play. When the game ends,
//! [`capture`] steps it again from its seed, on the same engine in the same
//! process, and checks that it ends the same way.
//!
//! One file per game, `<id>.json.gz`, holding two lines of JSON: the
//! [`Summary`], then the [`SavedGame`]. The list reads only the first line of
//! each file. A saved game holds both players' hands, so the routes that serve
//! it are for the host machine alone.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use arcana_core::actions::Action;
use arcana_core::engine::{new_game_first_player, try_step, EngineYield};
use arcana_core::legal_actions::is_mana_activation;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::record::GameRecord;
use arcana_core::registry::CardRegistry;
use arcana_core::render::{describe_action, object_label};
use arcana_core::stack::StackEntryKind;
use arcana_core::state::{GameResult, GameState};
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::types::{CounterKind, PlayerId};
use arcana_core::view::{decision_prompt, object_view, CardView};
use arcana_core::zones::Zone;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};

/// The file layout this build writes. A file with a higher number was written
/// by a later build and is left alone.
pub const FORMAT: u32 = 1;

/// A decision with more choices than this keeps the first ones and the one
/// taken; [`Move::legal`] still counts them all. Wide boards list up to a
/// thousand attacks or blocks.
const MAX_CHOICES: usize = 60;

/// One side of a saved game.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedSeat {
    pub name: String,
    pub human: bool,
    /// The bot's difficulty; `None` for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<String>,
    pub deck: String,
    /// The deck's colors, as letters.
    pub colors: Vec<char>,
    /// Life when the game ended.
    pub life: i32,
}

/// What the list of games shows.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Summary {
    pub format: u32,
    pub id: String,
    /// When the game ended, in milliseconds since 1970.
    pub ended_at: u64,
    /// The commit the server was built from.
    pub commit: String,
    pub seats: Vec<SavedSeat>,
    /// Who took the first turn.
    pub first: PlayerId,
    /// `None` is a draw.
    pub winner: Option<PlayerId>,
    /// Why it ended: "life", "conceded", "poison", "library" or "other".
    pub reason: String,
    pub turns: u32,
    /// Why the positions stop before the end, if they do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete: Option<String>,
}

/// A whole game: its positions and moves as they looked, and what a build that
/// still agrees with them needs to replay it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedGame {
    /// Each seat's deck, by card name, in the order it was given to the engine
    /// (the order decides the shuffle). Ids are not kept: they move when cards
    /// are added to the catalog.
    pub decks: Vec<Vec<String>>,
    pub seed: u64,
    pub actions: Vec<Action>,
    /// Were the players asked to order their triggered abilities? Absent in a
    /// game from before they were, which is replayed without
    /// ([`GameRecord::asks_order`](arcana_core::record::GameRecord::asks_order)).
    #[serde(default)]
    pub asks_order: bool,
    /// Every distinct look a card had; positions refer to them by index.
    pub cards: Vec<CardView>,
    pub positions: Vec<Position>,
    pub moves: Vec<Move>,
    /// The position after the last move.
    pub end: usize,
}

/// The table at one moment. Unlike the view a player is sent, it shows both
/// hands.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Position {
    pub turn: u32,
    pub phase: String,
    pub step: String,
    pub active: PlayerId,
    pub seats: Vec<SeatLook>,
    /// Top first.
    pub stack: Vec<StackLook>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SeatLook {
    pub life: i32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub poison: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub energy: u32,
    /// Unspent mana.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mana: u32,
    pub library: usize,
    /// Indices into [`SavedGame::cards`].
    pub hand: Vec<usize>,
    pub graveyard: Vec<usize>,
    pub exile: Vec<usize>,
    pub battlefield: Vec<PermanentLook>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PermanentLook {
    pub id: ObjectId,
    /// Index into [`SavedGame::cards`].
    pub card: usize,
    #[serde(flatten)]
    pub marks: Marks,
}

/// What is true of a permanent now, beside how its card looks.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Marks {
    #[serde(default, skip_serializing_if = "is_false")]
    pub tapped: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub damage: u32,
    /// Kind and number, by kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counters: Vec<(String, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_to: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub attacking: bool,
    /// The attacker this creature blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking: Option<ObjectId>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StackLook {
    pub by: PlayerId,
    pub name: String,
    /// A spell, as against an ability of the named card.
    pub spell: bool,
    /// What it targets: a card's name, or "P0" and "P1" for the players.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// An ability's printed text, so it reads as what it does, not only
    /// whose it is. `None` for a spell, and for an ability with no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// A triggered ability, as against an activated one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub triggered: bool,
}

/// One move, with the choices there were.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Move {
    /// The position it was made in.
    pub at: usize,
    pub by: PlayerId,
    pub kind: Kind,
    pub text: String,
    /// What the player was being asked, where the choices alone don't say
    /// ("Pay 2 life? …").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// How many choices there were, conceding aside. One is no choice.
    pub legal: usize,
    /// The choices in words, each wording once and conceding left out. Empty
    /// when there was no choice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind { Pass, Concede, Mulligan, Land, Cast, Ability, Mana, Attack, Block, Choice }

fn is_zero(n: &u32) -> bool { *n == 0 }
fn is_false(b: &bool) -> bool { !*b }

pub(crate) fn kind(a: &Action, state: &GameState, reg: &CardRegistry) -> Kind {
    match a {
        Action::PassPriority => Kind::Pass,
        Action::Concede => Kind::Concede,
        Action::MulliganKeep | Action::MulliganAgain | Action::BottomCards(_) => Kind::Mulligan,
        Action::PlayLand { .. } => Kind::Land,
        Action::CastSpell { .. } => Kind::Cast,
        Action::ActivateAbility { .. } if is_mana_activation(state, a, reg) => Kind::Mana,
        Action::ActivateAbility { .. } => Kind::Ability,
        Action::DeclareAttackers { .. } => Kind::Attack,
        Action::DeclareBlockers { .. } => Kind::Block,
        _ => Kind::Choice,
    }
}

fn counter_name(k: &CounterKind, reg: &CardRegistry) -> String {
    match k {
        CounterKind::PlusOnePlusOne => "+1/+1".into(),
        CounterKind::MinusOneMinusOne => "-1/-1".into(),
        CounterKind::Named(s) => reg.interner().resolve(*s).unwrap_or("other").to_string(),
        other => format!("{other:?}").to_lowercase(),
    }
}

pub(crate) fn marks(state: &GameState, reg: &CardRegistry, o: &GameObject) -> Marks {
    let combat = state.combat.as_ref();
    let mut counters: Vec<(String, u32)> = o.counters.iter()
        .filter(|(_, n)| **n > 0).map(|(k, n)| (counter_name(k, reg), *n)).collect();
    counters.sort();
    Marks {
        tapped: o.is_tapped(),
        damage: o.damage_marked,
        counters,
        // Gear whose creature has just left is not on anything to show.
        attached_to: o.attached_to.filter(|h| state.objects.get(*h).is_some()),
        attacking: combat.is_some_and(|c| c.attackers.iter().any(|a| a.object_id == o.id)),
        blocking: combat.and_then(|c| c.blockers.iter()
            .find(|b| b.object_id == o.id).map(|b| b.blocking)),
    }
}

/// The stack, top first.
pub(crate) fn stack_looks(state: &GameState, reg: &CardRegistry) -> Vec<StackLook> {
    state.stack.iter().rev().map(|e| StackLook {
        by: e.controller,
        name: match state.objects.get(e.source) {
            Some(_) => object_label(state, reg, e.source),
            // Sacrificed or destroyed since: by its last look.
            None => Some(object_view(state, reg, e.source).name).filter(|n| !n.is_empty())
                .unwrap_or_else(|| "a card that has left".into()),
        },
        spell: e.card_id().is_some(),
        targets: e.targets.targets.iter().map(|t| match t {
            TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) =>
                object_label(state, reg, *id),
            TargetChoice::Player(p) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) =>
                format!("P{p}"),
        }).collect(),
        text: arcana_core::render::stack_ability_text(state, reg, e),
        triggered: matches!(e.kind, StackEntryKind::TriggeredAbility { .. }),
    }).collect()
}

/// Collects positions and card looks, each distinct one once.
#[derive(Default)]
struct Album {
    cards: Vec<CardView>,
    card_at: HashMap<String, usize>,
    positions: Vec<Position>,
    position_at: HashMap<String, usize>,
}

impl Album {
    fn card(&mut self, state: &GameState, reg: &CardRegistry, id: ObjectId) -> usize {
        // The look alone: whose copy it is and whether it is tapped are the
        // position's to say.
        let mut v = object_view(state, reg, id);
        v.id = arcana_core::objects::NULL_OBJECT_ID;
        v.tapped = false;
        let key = serde_json::to_string(&v).expect("a card view serializes");
        *self.card_at.entry(key).or_insert_with(|| { self.cards.push(v); self.cards.len() - 1 })
    }

    fn position(&mut self, state: &GameState, reg: &CardRegistry) -> usize {
        let seats = (0..state.num_players()).map(|p| {
            let ps = state.player(p);
            let mut pile = |zone: Zone| -> Vec<usize> {
                let ids: Vec<ObjectId> = state.objects.objects_in_zone(zone)
                    .filter(|o| !zone.is_exile() || o.owner == p).map(|o| o.id).collect();
                ids.into_iter().map(|id| self.card(state, reg, id)).collect()
            };
            let (hand, graveyard, exile) =
                (pile(Zone::Hand(p)), pile(Zone::Graveyard(p)), pile(Zone::Exile));
            let battlefield = state.objects.objects_in_zone(Zone::Battlefield)
                .filter(|o| o.controller == p)
                .map(|o| PermanentLook {
                    id: o.id, card: self.card(state, reg, o.id), marks: marks(state, reg, o),
                }).collect();
            SeatLook {
                life: ps.life, poison: ps.poison_counters, energy: ps.energy,
                mana: ps.mana_pool.total() as u32,
                library: state.objects.objects_in_zone(Zone::Library(p)).count(),
                hand, graveyard, exile, battlefield,
            }
        }).collect();
        let stack = stack_looks(state, reg);
        let look = Position {
            turn: state.turn.turn_number,
            phase: format!("{:?}", state.turn.phase),
            step: format!("{:?}", state.turn.step),
            active: state.active_player(),
            seats, stack,
        };
        let key = serde_json::to_string(&look).expect("a position serializes");
        *self.position_at.entry(key).or_insert_with(|| {
            self.positions.push(look);
            self.positions.len() - 1
        })
    }
}

/// Why `winner` won, from the last move and the last position.
fn reason(state: &GameState, last: Option<&Action>, winner: Option<PlayerId>) -> &'static str {
    let Some(w) = winner else { return "other" };
    let loser = state.player(1 - w);
    if matches!(last, Some(Action::Concede)) { "conceded" }
    else if loser.life <= 0 { "life" }
    else if loser.poison_counters >= 10 { "poison" }
    else if state.objects.objects_in_zone(Zone::Library(1 - w)).next().is_none() { "library" }
    else { "other" }
}

/// Step a finished two-player game again from its seed and write down every
/// position and move. `seats` says who played; their final life is filled in.
///
/// The replay runs on the engine that just played the game, so it should end
/// the same way. If it does not, the positions up to the point where it
/// stopped are kept and [`Summary::incomplete`] says why.
pub fn capture(
    record: &GameRecord, reg: &CardRegistry, first: PlayerId, mut seats: Vec<SavedSeat>,
) -> (Summary, SavedGame) {
    let mut album = Album::default();
    let mut moves = Vec::with_capacity(record.actions.len());
    let (mut state, mut yld) =
        new_game_first_player(record.decks.clone(), reg, record.seed, first);
    let mut incomplete = None;
    for (n, a) in record.actions.iter().enumerate() {
        let EngineYield::PendingDecision { player, legal_actions, .. } = &yld else {
            incomplete = Some(format!("the replay ended after {n} of {} moves", record.actions.len()));
            break;
        };
        let at = album.position(&state, reg);
        let text = describe_action(a, &state, reg);
        let real: Vec<&Action> = legal_actions.iter().filter(|l| !matches!(l, Action::Concede)).collect();
        let mut choices: Vec<String> = Vec::new();
        if real.len() > 1 {
            for l in real.iter() {
                if choices.len() == MAX_CHOICES { break; }
                let words = describe_action(l, &state, reg);
                if !choices.contains(&words) { choices.push(words); }
            }
            // A block or a bottomed hand is built by the player, so it may be
            // no entry of the list; nor is a choice past the cap.
            if !matches!(a, Action::Concede) && !choices.contains(&text) { choices.push(text.clone()); }
        }
        moves.push(Move {
            at, by: *player, kind: kind(a, &state, reg), text,
            prompt: decision_prompt(&state, reg, *player),
            legal: real.len(), choices,
        });
        match try_step(&state, a.clone(), reg) {
            Ok(next) => (state, yld) = next,
            Err(why) => {
                incomplete = Some(format!("move {} of {} is not legal in the replay: {why}", n + 1, record.actions.len()));
                break;
            }
        }
    }
    let end = album.position(&state, reg);
    let got = match &yld { EngineYield::GameOver(r) => Some(r.clone()), _ => None };
    if incomplete.is_none() && got != record.result {
        incomplete = Some(format!("the replay ended as {got:?}, the game as {:?}", record.result));
    }
    let winner = match record.result { Some(GameResult::Win(p)) => Some(p), _ => None };
    for (p, s) in seats.iter_mut().enumerate() { s.life = state.player(p as PlayerId).life; }
    let ended_at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let name = |c: &arcana_core::types::CardId| reg.get(*c)
        .and_then(|d| reg.interner().resolve(d.name)).unwrap_or("").to_string();
    let summary = Summary {
        format: FORMAT,
        // Sorts by time; the seed's tail keeps two games of one millisecond apart.
        id: format!("{ended_at:013}-{:04x}", record.seed & 0xffff),
        ended_at,
        commit: env!("ARCANA_COMMIT").to_string(),
        seats, first, winner,
        reason: reason(&state, record.actions.last(), winner).to_string(),
        turns: state.turn.turn_number,
        incomplete,
    };
    let game = SavedGame {
        decks: record.decks.iter().map(|d| d.iter().map(name).collect()).collect(),
        seed: record.seed,
        actions: record.actions.clone(),
        asks_order: record.asks_order,
        cards: album.cards, positions: album.positions, moves, end,
    };
    (summary, game)
}

/// The directory of saved games. `None` keeps nothing.
pub struct GameStore {
    dir: Option<PathBuf>,
}

const SUFFIX: &str = ".json.gz";

/// Whose choices a review scores: the player's, or the other seat's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Whose { Player, Opponent }

impl Whose {
    /// A game's review, beside it. Not a name the list takes for a game.
    fn suffix(self) -> &'static str {
        match self { Whose::Player => ".review.gz", Whose::Opponent => ".review-opponent.gz" }
    }
}

impl GameStore {
    /// The directory is created at once, so a path that cannot be used is
    /// reported at startup and not after the first game.
    pub fn new(dir: Option<PathBuf>) -> Self {
        if let Some(d) = &dir {
            if let Err(e) = std::fs::create_dir_all(d) {
                eprintln!("[arcana-web] games cannot be kept in {}: {e}", d.display());
                return Self { dir: None };
            }
        }
        Self { dir }
    }

    pub fn enabled(&self) -> bool { self.dir.is_some() }

    /// An id becomes a file name, so it may hold only what [`capture`] puts in
    /// one.
    fn path(&self, id: &str) -> Result<PathBuf, String> {
        let ok = (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !ok { return Err("not a saved game's id".into()); }
        let dir = self.dir.as_ref().ok_or("this server is not keeping games")?;
        Ok(dir.join(format!("{id}{SUFFIX}")))
    }

    pub fn save(&self, summary: &Summary, game: &SavedGame) -> Result<(), String> {
        let path = self.path(&summary.id)?;
        let tmp = path.with_extension("tmp");
        let write = || -> std::io::Result<()> {
            let file = std::fs::File::create(&tmp)?;
            let mut gz = GzEncoder::new(std::io::BufWriter::new(file), Compression::default());
            serde_json::to_writer(&mut gz, summary)?;
            gz.write_all(b"\n")?;
            serde_json::to_writer(&mut gz, game)?;
            gz.write_all(b"\n")?;
            gz.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            std::fs::rename(&tmp, &path)
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("couldn't save the game: {e}")
        })
    }

    /// Every game this build can read, newest first, and how many files it
    /// could not.
    pub fn list(&self) -> Result<(Vec<Summary>, usize), String> {
        let dir = self.dir.as_ref().ok_or("this server is not keeping games")?;
        let (mut games, mut unreadable) = (Vec::new(), 0);
        for entry in std::fs::read_dir(dir).map_err(|e| format!("couldn't read the saved games: {e}"))? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(SUFFIX)) else { continue };
            match self.read(id, false) {
                Ok((s, _)) => games.push(s),
                Err(_) => unreadable += 1,
            }
        }
        games.sort_by(|a, b| b.id.cmp(&a.id));
        Ok((games, unreadable))
    }

    /// A game's summary and, with `whole`, its second line as it stands in the
    /// file.
    fn read(&self, id: &str, whole: bool) -> Result<(Summary, String), String> {
        let path = self.path(id)?;
        let file = std::fs::File::open(&path).map_err(|_| "there is no such game".to_string())?;
        let mut lines = BufReader::new(GzDecoder::new(BufReader::new(file)));
        let damaged = |e: &dyn std::fmt::Display| format!("the saved game is damaged: {e}");
        let mut head = String::new();
        lines.read_line(&mut head).map_err(|e| damaged(&e))?;
        let summary: Summary = serde_json::from_str(&head).map_err(|e| damaged(&e))?;
        if summary.format > FORMAT {
            return Err("the game was saved by a later version".into());
        }
        if summary.id != id { return Err(damaged(&"its name and its contents disagree")); }
        let mut body = String::new();
        if whole {
            lines.read_to_string(&mut body).map_err(|e| damaged(&e))?;
            body.truncate(body.trim_end().len());
        }
        Ok((summary, body))
    }

    /// Every game file's id, with its size and when it was written: enough to
    /// tell a file that has not changed since it was last read.
    pub fn files(&self) -> Result<Vec<(String, (u64, u128))>, String> {
        let dir = self.dir.as_ref().ok_or("this server is not keeping games")?;
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir).map_err(|e| format!("couldn't read the saved games: {e}"))? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(SUFFIX)) else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            let written = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            files.push((id.to_string(), (meta.len(), written)));
        }
        Ok(files)
    }

    /// A game's summary and its second line, the whole game, as it stands in
    /// the file.
    pub fn lines(&self, id: &str) -> Result<(Summary, String), String> { self.read(id, true) }

    /// One game as JSON, `{"summary": …, "game": …}`.
    pub fn load(&self, id: &str) -> Result<String, String> {
        let (summary, body) = self.read(id, true)?;
        let head = serde_json::to_string(&summary).map_err(|e| e.to_string())?;
        Ok(format!("{{\"summary\":{head},\"game\":{body}}}"))
    }

    /// One game, read back into what was saved.
    pub fn open(&self, id: &str) -> Result<(Summary, SavedGame), String> {
        let (summary, body) = self.read(id, true)?;
        let game = serde_json::from_str(&body).map_err(|e| format!("the saved game is damaged: {e}"))?;
        Ok((summary, game))
    }

    /// The game's reviews go with it.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let path = self.path(id)?;
        std::fs::remove_file(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "there is no such game".to_string(),
            _ => format!("couldn't delete the game: {e}"),
        })?;
        for whose in [Whose::Player, Whose::Opponent] {
            let _ = std::fs::remove_file(self.review_path(&path, whose));
        }
        Ok(())
    }

    fn review_path(&self, game: &std::path::Path, whose: Whose) -> PathBuf {
        let name = game.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        game.with_file_name(format!("{}{}", name.strip_suffix(SUFFIX).unwrap_or(name), whose.suffix()))
    }

    /// Keep `text`, one line of JSON, as a review of a game that is still
    /// here; a game deleted while it was scored gets none.
    pub fn save_review(&self, id: &str, whose: Whose, text: &str) -> Result<(), String> {
        let game = self.path(id)?;
        if !game.exists() { return Err("there is no such game".into()); }
        let path = self.review_path(&game, whose);
        let tmp = path.with_extension("tmp");
        let write = || -> std::io::Result<()> {
            let file = std::fs::File::create(&tmp)?;
            let mut gz = GzEncoder::new(std::io::BufWriter::new(file), Compression::default());
            gz.write_all(text.as_bytes())?;
            gz.write_all(b"\n")?;
            gz.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            std::fs::rename(&tmp, &path)
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("couldn't save the review: {e}")
        })
    }

    /// A review of the game as it was kept, if it has one.
    pub fn review(&self, id: &str, whose: Whose) -> Result<Option<String>, String> {
        let path = self.review_path(&self.path(id)?, whose);
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("couldn't read the review: {e}")),
        };
        let mut text = String::new();
        GzDecoder::new(BufReader::new(file)).read_to_string(&mut text)
            .map_err(|e| format!("the saved review is damaged: {e}"))?;
        text.truncate(text.trim_end().len());
        Ok(Some(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameCore, SaveNote, HUMAN};
    use arcana_core::types::CardId;
    use std::sync::{Arc, OnceLock};

    fn catalog() -> &'static CardRegistry {
        static REG: OnceLock<&'static CardRegistry> = OnceLock::new();
        REG.get_or_init(|| Box::leak(Box::new(arcana_cards::build_catalog())))
    }

    /// A directory of its own for one test, removed when the test is done.
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    fn scratch(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("arcana-games-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Scratch(dir)
    }

    fn deck() -> Vec<CardId> { arcana_ai::deckeval::sample_deck(catalog(), crate::DECK_SEED) }

    /// Play on with the first land, cast or attack there is, else pass, until
    /// the game ends; `see` is shown every state on the way.
    fn play_out(core: &mut GameCore, mut see: impl FnMut(&GameCore, &crate::StateResponse)) -> crate::StateResponse {
        let mut st = core.snapshot();
        for _ in 0..3000 {
            see(core, &st);
            if st.view.game_over.is_some() { return st; }
            let legal = &st.view.legal;
            let pick = |start: &str| legal.iter().find(|a| a.label.starts_with(start) && a.label != "Attack with nothing");
            let a = ["Keep", "Play ", "Attack with", "Cast "].iter().find_map(|s| pick(s))
                .or_else(|| pick("Pass"))
                .or_else(|| legal.iter().find(|a| a.label != "Concede"))
                .expect("something to do").index;
            st = core.apply_index(a).expect("a listed action applies");
        }
        panic!("the game did not end");
    }

    /// The saved positions are those the player saw: at each decision, the life
    /// totals, the player's hand and both boards in the file match the view
    /// that was served then, whoever went first.
    #[test]
    fn a_finished_game_is_saved_as_it_was_played() {
        for first in [0, 1] { saved_as_played(first); }
    }

    fn saved_as_played(first: PlayerId) {
        let dir = scratch(&format!("played-{first}"));
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let cfg: crate::MatchConfig = serde_json::from_value(serde_json::json!({
            "seats": [
                { "kind": "Local", "profile": { "name": "Robin" }, "deck": deck(),
                  "identity": { "name": "My Pile", "colors": 0, "portrait": null, "archetype": "" } },
                { "kind": "Bot", "profile": { "name": "The Cleric" }, "deck": deck(), "difficulty": "Easy" },
            ],
            "first_player": { "kind": "Seat", "index": first }, "seed": 11,
        })).unwrap();
        let mut core = GameCore::from_match_config(catalog(), &cfg).unwrap();
        core.keep_in(store.clone());
        let mut seen = Vec::new();
        let last = play_out(&mut core, |core, st| {
            if st.view.game_over.is_none() {
                assert_eq!(st.saved, None, "not before the end");
                seen.push((core.record().actions.len(), st.view.clone()));
            }
        });
        let Some(SaveNote::Id(id)) = last.saved.clone() else { panic!("not saved: {:?}", last.saved) };
        // Asked again, the finished game is the same file.
        assert_eq!(core.snapshot().saved, last.saved);
        let (games, unreadable) = store.list().unwrap();
        assert_eq!((games.len(), unreadable), (1, 0));
        let s = &games[0];
        assert_eq!((s.id.as_str(), s.incomplete.as_deref(), s.first), (id.as_str(), None, first));
        assert_eq!((s.seats[0].name.as_str(), s.seats[0].deck.as_str()), ("Robin", "My Pile"));
        assert_eq!((s.seats[1].name.as_str(), s.seats[1].difficulty.as_deref()), ("The Cleric", Some("Easy")));
        assert!(!s.seats[1].deck.is_empty() && s.seats[1].deck != "Unnamed Deck", "{}", s.seats[1].deck);
        assert_eq!(s.winner.map(|p| format!("Win(P{p})")), last.view.game_over);
        assert!(s.seats[0].human && !s.seats[1].human);
        assert_eq!(s.seats.iter().map(|x| x.life).collect::<Vec<_>>(),
                   last.view.players.iter().map(|p| p.life).collect::<Vec<_>>());

        let v: serde_json::Value = serde_json::from_str(&store.load(&id).unwrap()).unwrap();
        let g: SavedGame = serde_json::from_value(v["game"].clone()).unwrap();
        assert_eq!(g.moves.len(), core.record().actions.len());
        assert_eq!(g.actions, core.record().actions);
        assert_eq!(g.decks[0].len(), deck().len());
        assert!(seen.len() > 10, "only {} decisions compared", seen.len());
        let names = |ix: &[usize]| { let mut n: Vec<&str> = ix.iter().map(|&i| g.cards[i].name.as_str()).collect(); n.sort(); n.join("|") };
        let mut boards = 0;
        for (n, view) in &seen {
            let (m, at) = (&g.moves[*n], &g.positions[g.moves[*n].at]);
            assert_eq!(m.by, HUMAN, "move {n}");
            assert_eq!(at.turn, view.turn, "move {n}");
            assert!(m.choices.contains(&m.text), "move {n}: {} of {:?}", m.text, m.choices);
            let mut hand: Vec<&str> = view.players[0].hand.iter().map(|c| c.name.as_str()).collect();
            hand.sort();
            assert_eq!(names(&at.seats[0].hand), hand.join("|"), "move {n}");
            for (look, p) in at.seats.iter().zip(&view.players) {
                assert_eq!((look.life, look.library, look.hand.len()), (p.life, p.library_count, p.hand_count), "move {n}");
                let got: Vec<_> = look.battlefield.iter().map(|c| {
                    let card = &g.cards[c.card];
                    (c.id, card.name.clone(), card.power, card.toughness, c.marks.tapped)
                }).collect();
                let want: Vec<_> = p.battlefield.iter()
                    .map(|c| (c.id, c.name.clone(), c.power, c.toughness, c.tapped)).collect();
                boards += want.len();
                assert_eq!(got, want, "move {n}");
            }
        }
        assert!(boards > 0, "a permanent was compared");
    }

    /// The replay is checked: a record whose result the engine does not reach
    /// is kept, and says so.
    #[test]
    fn a_replay_that_ends_otherwise_is_marked() {
        let mut core = GameCore::new_with_deck(catalog(), 11, deck());
        play_out(&mut core, |_, _| {});
        let mut record = core.record().clone();
        let seats = || vec![SavedSeat { human: true, ..Default::default() }, SavedSeat::default()];
        assert_eq!(capture(&record, catalog(), 0, seats()).0.incomplete, None);
        record.actions.pop();
        let (s, g) = capture(&record, catalog(), 0, seats());
        assert!(s.incomplete.is_some_and(|w| w.contains("the replay ended as None")), "cut short");
        assert_eq!(g.moves.len(), record.actions.len());
    }

    /// A networked game would show each player the other's hand.
    #[test]
    fn a_networked_game_is_not_saved() {
        let dir = scratch("networked");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let mut core = GameCore::new_two_human(catalog(), 3, deck(), deck(), 0);
        core.keep_in(store.clone());
        for _ in 0..40 {
            let seat = { core.snapshot_for(0); core.awaiting_seat() };
            let Some(seat) = seat else { break };
            let legal = core.snapshot_for(seat).view.legal;
            let i = legal.iter().find(|a| a.label == "Concede").map_or(0, |a| a.index);
            core.apply_index_for(seat, i).unwrap();
        }
        let end = core.snapshot_for(0);
        assert!(end.view.game_over.is_some(), "the game ended");
        assert_eq!(end.saved, None);
        assert_eq!(store.list().unwrap(), (Vec::new(), 0));
    }

    /// The result still reaches the player when the disk does not cooperate.
    #[test]
    fn a_failed_save_is_reported_with_the_result() {
        let dir = scratch("failed");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let mut core = GameCore::new_with_deck(catalog(), 11, deck());
        core.keep_in(store);
        std::fs::remove_dir_all(&dir.0).unwrap();
        let end = play_out(&mut core, |_, _| {});
        assert!(matches!(&end.saved, Some(SaveNote::Error(e)) if e.contains("couldn't save the game")), "{:?}", end.saved);
    }

    #[test]
    fn the_store_lists_loads_and_deletes_only_its_own_games() {
        let dir = scratch("store");
        let store = GameStore::new(Some(dir.0.clone()));
        let game = SavedGame { decks: vec![], seed: 1, actions: vec![], asks_order: true, cards: vec![], positions: vec![], moves: vec![], end: 0 };
        let summary = |id: &str, format| Summary {
            format, id: id.into(), ended_at: 1, commit: "x".into(), seats: vec![], first: 0, winner: None,
            reason: "other".into(), turns: 1, incomplete: None };
        store.save(&summary("0000000000001-0001", FORMAT), &game).unwrap();
        store.save(&summary("0000000000002-0001", FORMAT), &game).unwrap();
        store.save(&summary("0000000000003-0001", FORMAT + 1), &game).unwrap();
        std::fs::write(dir.0.join("0000000000004-0001.json.gz"), "not a game").unwrap();
        std::fs::write(dir.0.join("notes.txt"), "someone else's").unwrap();
        let (games, unreadable) = store.list().unwrap();
        assert_eq!(games.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
                   ["0000000000002-0001", "0000000000001-0001"], "newest first");
        assert_eq!(unreadable, 2, "a later format and a damaged file");
        let v: serde_json::Value = serde_json::from_str(&store.load("0000000000001-0001").unwrap()).unwrap();
        assert_eq!((v["summary"]["turns"].as_u64(), v["game"]["seed"].as_u64()), (Some(1), Some(1)));
        assert!(store.load("0000000000003-0001").unwrap_err().contains("later version"));
        for bad in ["", "../notes", "a/b", "notes.txt", "0000000000009-0001"] {
            assert!(store.load(bad).is_err() && store.delete(bad).is_err(), "{bad}");
        }
        store.delete("0000000000001-0001").unwrap();
        assert!(store.load("0000000000001-0001").is_err());
        assert_eq!(store.list().unwrap().0.len(), 1);
        assert!(dir.0.join("notes.txt").exists());
        let off = GameStore::new(None);
        assert!(!off.enabled() && off.list().is_err());
    }
}
