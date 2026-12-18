//! Recorded games read from disk: teacher-corpus shards
//! (`arcana_ai`'s `search::teacher_corpus`, tab-separated `cfg`, `game`,
//! `lab` and `end` rows) and [`GameRecord`] JSON written by
//! `arcana selfplay`.
//!
//! A shard carries a game's decisions only on its `end` row, so a game the
//! run never finished has labels and no moves; it is counted, not returned.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use arcana_core::actions::Action;
use arcana_core::record::GameRecord;
use arcana_core::state::GameResult;
use arcana_core::types::{CardId, PlayerId};

/// Where a game's two decks come from.
#[derive(Clone, Debug, PartialEq)]
pub enum DeckSource {
    /// Indices into the field the manifest pins.
    Field([usize; 2]),
    /// Indices into the capsule's five decks.
    Capsule([usize; 2]),
    /// The decks themselves, from a [`GameRecord`]. Card ids are the writing
    /// catalog's, so an older record can name other cards today.
    Inline(Vec<Vec<CardId>>),
}

/// The moves of a game, in order.
#[derive(Clone, Debug)]
pub enum Moves {
    /// Indices into each decision's legal list.
    Indices(Vec<usize>),
    Actions(Vec<Action>),
}

impl Moves {
    pub fn len(&self) -> usize {
        match self {
            Moves::Indices(v) => v.len(),
            Moves::Actions(v) => v.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Candidate {
    /// A legal action, by its index.
    Action(usize),
    /// A play of this many actions (taps, then the cast). The corpus records
    /// its length and score, not its actions.
    Play(usize),
}

/// How the move made compares with the teacher's scores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// The move made has the best score (ties included).
    Agree,
    /// Something scored higher, by this much.
    Gap(f32),
    /// The teacher did not score the move made (it evaluates at most ten
    /// candidates, and scores a play whole rather than by its first tap).
    Unscored,
    /// The row carries no candidate scores (self-play rows).
    NoScores,
}

#[derive(Clone, Debug)]
pub struct Label {
    pub player: PlayerId,
    pub turn: u32,
    pub legal_len: usize,
    pub chosen: usize,
    /// The mover's value in [-1, 1]; `None` when no search ran.
    pub value: Option<f32>,
    pub candidates: Vec<(Candidate, f32)>,
    /// Self-play's burst phase; phase 2 is labeled even when forced.
    pub phase: Option<u8>,
}

impl Label {
    pub fn verdict(&self) -> Verdict {
        if self.candidates.is_empty() {
            return Verdict::NoScores;
        }
        let best = self.candidates.iter().map(|c| c.1).fold(f32::NEG_INFINITY, f32::max);
        match self.candidates.iter().find(|c| c.0 == Candidate::Action(self.chosen)) {
            None => Verdict::Unscored,
            Some(&(_, s)) if s >= best => Verdict::Agree,
            Some(&(_, s)) => Verdict::Gap(best - s),
        }
    }
}

/// A finished (or stopped) game's recorded ending.
#[derive(Clone, Debug, PartialEq)]
pub enum Ending {
    Win(PlayerId),
    Draw,
    /// Stopped by the decision cap or the wall clock, a decision pending.
    Stopped(String),
    /// Stopped on an empty legal list.
    Stuck,
    /// A record of a game still in progress.
    Open,
}

#[derive(Clone, Debug)]
pub struct Game {
    pub key: String,
    /// The shard's settings, or the record's path.
    pub settings: String,
    pub decks: DeckSource,
    pub engine_seed: u64,
    pub moves: Moves,
    pub labels: BTreeMap<usize, Label>,
    /// Every `stride`-th decision with a choice is labeled; `None` when the
    /// game carries no labels at all.
    pub stride: Option<u64>,
    pub ending: Ending,
}

#[derive(Debug, Default)]
pub struct Loaded {
    pub games: Vec<Game>,
    /// `game` rows with no `end` row.
    pub unfinished: usize,
}

pub fn load(path: &Path) -> Result<Loaded> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    if path.extension().is_some_and(|e| e == "json") {
        let r: GameRecord = serde_json::from_str(&text)
            .with_context(|| format!("parsing {} as a GameRecord", path.display()))?;
        ensure!(r.decks.len() == 2, "{}: {} players; the inspector shows two", path.display(), r.decks.len());
        let ending = match r.result {
            Some(GameResult::Win(p)) => Ending::Win(p),
            Some(_) => Ending::Draw,
            None => Ending::Open,
        };
        let game = Game {
            key: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            settings: "game record".into(),
            decks: DeckSource::Inline(r.decks),
            engine_seed: r.seed,
            moves: Moves::Actions(r.actions),
            labels: BTreeMap::new(),
            stride: None,
            ending,
        };
        return Ok(Loaded { games: vec![game], unfinished: 0 });
    }
    parse_shard(&text).with_context(|| format!("parsing {}", path.display()))
}

pub fn parse_shard(text: &str) -> Result<Loaded> {
    let mut out = Loaded::default();
    let mut settings = String::new();
    let mut stride = None;
    // Games open between their `game` and `end` rows, by key.
    let mut open: BTreeMap<String, Game> = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        // Anything else is libtest's own output, or the closing `done` row.
        if !matches!(f[0], "cfg" | "game" | "lab" | "end") {
            continue;
        }
        (|| -> Result<()> {
            match f[0] {
                "cfg" => {
                    settings = f[1..].join("  ");
                    stride = Some(f.iter().find_map(|t| t.strip_prefix("stride "))
                        .context("no stride in the cfg row")?.parse::<u64>()?.max(1));
                }
                "game" => {
                    ensure!(f.len() >= 7, "{} fields in a game row", f.len());
                    ensure!(stride.is_some(), "a game row before the cfg row");
                    let seats = [f[2].parse()?, f[3].parse()?];
                    let decks = match f[1].split(':').next() {
                        Some("field") => DeckSource::Field(seats),
                        Some("capsule") => DeckSource::Capsule(seats),
                        _ => bail!("game {:?} is of neither the field nor the capsule", f[1]),
                    };
                    let game = Game {
                        key: f[1].into(),
                        settings: settings.clone(),
                        decks,
                        engine_seed: f[4].parse()?,
                        moves: Moves::Indices(Vec::new()),
                        labels: BTreeMap::new(),
                        stride,
                        ending: Ending::Open,
                    };
                    ensure!(open.insert(f[1].into(), game).is_none(), "game {} opened twice", f[1]);
                }
                "lab" => {
                    ensure!(f.len() == 9, "{} fields in a lab row, not 9", f.len());
                    let g = open.get_mut(f[1]).with_context(|| format!("a label for {}, which is not open", f[1]))?;
                    let (candidates, phase, searched) = parse_scores(f[8])?;
                    let value: f32 = f[7].parse()?;
                    ensure!(value.is_finite(), "value {value}");
                    g.labels.insert(f[2].parse()?, Label {
                        player: f[3].parse()?,
                        turn: f[4].parse()?,
                        legal_len: f[5].parse()?,
                        chosen: f[6].parse()?,
                        value: searched.then_some(value),
                        candidates,
                        phase,
                    });
                }
                _ => {
                    ensure!(f.len() >= 7, "{} fields in an end row", f.len());
                    let mut g = open.remove(f[1]).with_context(|| format!("an end for {}, which is not open", f[1]))?;
                    let acts: Vec<usize> = f[6].split(',').filter(|x| !x.is_empty())
                        .map(|x| x.parse()).collect::<std::result::Result<_, _>>()?;
                    ensure!(acts.len() == f[2].parse::<usize>()?, "{} moves listed, {} counted", acts.len(), f[2]);
                    g.moves = Moves::Indices(acts);
                    g.ending = match f[3] {
                        "win" => Ending::Win(f[4].parse()?),
                        "draw" => Ending::Draw,
                        "stuck" => Ending::Stuck,
                        "cap" | "wall" => Ending::Stopped(f[3].into()),
                        other => bail!("ending {other:?}"),
                    };
                    out.games.push(g);
                }
            }
            Ok(())
        })().with_context(|| format!("line {}", n + 1))?;
    }
    out.unfinished = open.len();
    Ok(out)
}

type Scores = (Vec<(Candidate, f32)>, Option<u8>, bool);

/// A label's last field: `i:score;p<n>:score;…` from a teacher, or
/// `vsearch=<0|1>;phase=<n>` from self-play.
fn parse_scores(s: &str) -> Result<Scores> {
    if let Some(rest) = s.strip_prefix("vsearch=") {
        let (v, ph) = rest.split_once(";phase=").with_context(|| format!("self-play field {s:?}"))?;
        return Ok((Vec::new(), Some(ph.parse()?), v == "1"));
    }
    let cands = s.split(';').filter(|c| !c.is_empty()).map(|c| {
        let (k, v) = c.split_once(':').with_context(|| format!("candidate {c:?}"))?;
        let v: f32 = v.parse()?;
        ensure!(v.is_finite(), "candidate {c:?}");
        Ok((match k.strip_prefix('p') {
            Some(n) => Candidate::Play(n.parse()?),
            None => Candidate::Action(k.parse()?),
        }, v))
    }).collect::<Result<Vec<_>>>()?;
    Ok((cands, None, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARD: &str = "\ncfg\tcorpus\tfield\tbase 1\tstride 1\tpimc 16/160/10\n\
        game\tfield:7:20\t0\t8\t99\t1\t2\n\
        lab\tfield:7:20\t0\t0\t1\t2\t1\t0.5000\t0:0.5000;1:-0.2500\n\
        lab\tfield:7:20\t1\t1\t1\t3\t0\t0.3000\t0:0.3000;p2:0.3000\n\
        lab\tfield:7:20\t2\t1\t1\t3\t2\t0.1000\t0:0.1000;p2:0.0000\n\
        end\tfield:7:20\t3\twin\t1\t2.50\t1,0,2\n\
        game\tfield:7:21\t8\t0\t98\t1\t2\n\
        done\tfield\t0/1\ntest result: ok\n";

    #[test]
    fn a_shard_parses_with_its_verdicts_and_counts_the_unfinished_game() {
        let l = parse_shard(SHARD).unwrap();
        assert_eq!((l.games.len(), l.unfinished), (1, 1));
        let g = &l.games[0];
        assert_eq!((g.decks.clone(), g.engine_seed, g.stride), (DeckSource::Field([0, 8]), 99, Some(1)));
        assert_eq!((g.moves.len(), g.ending.clone()), (3, Ending::Win(1)));
        assert_eq!(g.labels[&0].verdict(), Verdict::Gap(0.75));
        assert_eq!(g.labels[&1].verdict(), Verdict::Agree, "a tie is not a disagreement");
        assert_eq!(g.labels[&2].verdict(), Verdict::Unscored);
    }

    #[test]
    fn self_play_labels_carry_a_value_only_when_a_search_ran() {
        let mk = |tail: &str| SHARD.replace("0:0.5000;1:-0.2500", tail);
        let on = parse_shard(&mk("vsearch=1;phase=3")).unwrap();
        assert_eq!((on.games[0].labels[&0].value, on.games[0].labels[&0].phase), (Some(0.5), Some(3)));
        let off = parse_shard(&mk("vsearch=0;phase=1")).unwrap();
        assert_eq!(off.games[0].labels[&0].value, None);
        assert_eq!(off.games[0].labels[&0].verdict(), Verdict::NoScores);
    }

    #[test]
    fn a_malformed_row_is_an_error_naming_its_line() {
        for (from, to) in [("1,0,2", "1,0"), ("\t99\t", "\tx\t"), ("1:-0.2500", "1:NaN"), ("\twin\t", "\twon\t")] {
            let e = format!("{:#}", parse_shard(&SHARD.replace(from, to)).unwrap_err());
            assert!(e.contains("line "), "{from} -> {to}: {e}");
        }
    }
}
