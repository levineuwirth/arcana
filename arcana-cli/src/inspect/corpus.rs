// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Recorded games read from disk: teacher-corpus shards
//! (`arcana_ai`'s `search::teacher_corpus`, tab-separated `cfg`, `game`,
//! `lab` and `end` rows) and [`GameRecord`] JSON written by
//! `arcana selfplay`.
//!
//! A shard carries a game's decisions only on its `end` row, so a game the
//! run never finished has labels and no moves; it is counted, not returned.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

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
    /// The same candidates' scores from a second labeling, in order.
    pub second: Option<Vec<f32>>,
    /// Self-play's burst phase; phase 2 is labeled even when forced.
    pub phase: Option<u8>,
}

impl Label {
    /// The candidate the move made is, as far as the file alone can say: a
    /// play's first tap is not a candidate. `Timeline::made` knows more.
    pub fn made_in_file(&self) -> Option<usize> {
        self.candidates.iter().position(|c| c.0 == Candidate::Action(self.chosen))
    }

    /// The candidate with the best score, the first of equals.
    pub fn best(&self) -> Option<usize> {
        (0..self.candidates.len()).reduce(|b, i| if self.candidates[i].1 > self.candidates[b].1 { i } else { b })
    }

    /// The verdict on taking candidate `made`.
    pub fn verdict(&self, made: Option<usize>) -> Verdict {
        if self.candidates.is_empty() {
            return Verdict::NoScores;
        }
        let (Some(made), Some(best)) = (made, self.best()) else { return Verdict::Unscored };
        let gap = self.candidates[best].1 - self.candidates[made].1;
        if gap > 0.0 { Verdict::Gap(gap) } else { Verdict::Agree }
    }

    /// How much higher than candidate `made` the second labeling scored the line
    /// the first one liked best; negative when it prefers `made`.
    /// `None` without a second labeling or a score for the move made.
    pub fn second_gap(&self, made: Option<usize>) -> Option<f32> {
        let second = self.second.as_ref()?;
        Some(second[self.best()?] - second[made?])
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
    /// The second labeling's budget, once [`attach_second`] has found one.
    pub second: Option<String>,
}

impl Game {
    /// The teacher's budget in its `cfg` row, as `16/160/10`.
    pub fn budget(&self) -> Option<&str> {
        self.settings.split("  ").find_map(|t| t.strip_prefix("pimc ")).filter(|b| *b != "none")
    }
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
            second: None,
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
                        second: None,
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
                        second: None,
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

/// Attach a second labeling of `games` from `path`, a shard or a directory of
/// them, and return how many games it covers. The two labelings must be of
/// one game: the same seed and moves, the same labels, the same candidates in
/// the same order (PIMC picks them without a seed, so they are). Anything
/// else is an error rather than a quiet mismatch.
pub fn attach_second(games: &mut [Game], path: &Path) -> Result<usize> {
    let files: Vec<PathBuf> = if path.is_dir() {
        // The shards' `.err` and `.tsv.ok` sidecars sit beside them.
        let mut v = std::fs::read_dir(path).with_context(|| format!("reading {}", path.display()))?
            .map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>()?;
        v.retain(|p| p.extension().is_some_and(|e| e == "tsv"));
        v.sort();
        v
    } else {
        vec![path.to_path_buf()]
    };
    ensure!(!files.is_empty(), "no .tsv shards in {}", path.display());
    let wanted: HashSet<String> = games.iter().map(|g| g.key.clone()).collect();
    for file in files {
        let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        // Parse only the rows of the games asked for; a set runs to 200 MB.
        let mine: Vec<&str> = text.lines().filter(|l| {
            let mut f = l.split('\t');
            match f.next() {
                Some("cfg") => true,
                Some("game" | "lab" | "end") => f.next().is_some_and(|k| wanted.contains(k)),
                _ => false,
            }
        }).collect();
        if mine.len() < 2 { continue; }
        let other = parse_shard(&mine.join("\n")).with_context(|| format!("parsing {}", file.display()))?;
        for o in &other.games {
            // A key alone recurs across base seeds; the engine seed does not.
            for g in games.iter_mut().filter(|g| g.key == o.key && g.engine_seed == o.engine_seed) {
                attach_game(g, o).with_context(|| format!("{} in {}", o.key, file.display()))?;
            }
        }
    }
    let n = games.iter().filter(|g| g.second.is_some()).count();
    ensure!(n > 0, "{} labels none of these games again", path.display());
    Ok(n)
}

fn attach_game(g: &mut Game, o: &Game) -> Result<()> {
    ensure!(g.second.is_none(), "labeled a second time twice");
    let (Some(a), Some(b)) = (g.budget(), o.budget()) else { bail!("no teacher budget in a cfg row") };
    ensure!(a != b, "both labelings are PIMC {a}; a second one needs its own budget");
    let budget = b.to_string();
    let (Moves::Indices(x), Moves::Indices(y)) = (&g.moves, &o.moves) else { bail!("not a corpus game") };
    let shared = x.len().min(y.len());
    ensure!(x[..shared] == y[..shared], "the two labelings' moves differ");
    if x.len() != y.len() {
        // The wall clock can stop one labeling of a long game sooner.
        let shorter = if x.len() < y.len() { &g.ending } else { &o.ending };
        ensure!(*shorter == Ending::Stopped("wall".into()), "one labeling ends at {shared} moves, {shorter:?}");
    }
    ensure!(g.labels.range(..shared).map(|l| l.0).eq(o.labels.range(..shared).map(|l| l.0)),
        "the two labelings label different decisions");
    for (n, l) in g.labels.range_mut(..shared) {
        let m = &o.labels[n];
        ensure!((l.player, l.turn, l.legal_len, l.chosen) == (m.player, m.turn, m.legal_len, m.chosen)
            && l.candidates.iter().map(|c| c.0).eq(m.candidates.iter().map(|c| c.0)),
            "decision {n}: the two labelings score different candidates");
        l.second = Some(m.candidates.iter().map(|c| c.1).collect());
    }
    g.second = Some(budget);
    Ok(())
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
        assert_eq!(g.labels[&0].verdict(g.labels[&0].made_in_file()), Verdict::Gap(0.75));
        assert_eq!(g.labels[&1].verdict(g.labels[&1].made_in_file()), Verdict::Agree, "a tie is not a disagreement");
        assert_eq!(g.labels[&2].verdict(g.labels[&2].made_in_file()), Verdict::Unscored);
    }

    #[test]
    fn self_play_labels_carry_a_value_only_when_a_search_ran() {
        let mk = |tail: &str| SHARD.replace("0:0.5000;1:-0.2500", tail);
        let on = parse_shard(&mk("vsearch=1;phase=3")).unwrap();
        assert_eq!((on.games[0].labels[&0].value, on.games[0].labels[&0].phase), (Some(0.5), Some(3)));
        let off = parse_shard(&mk("vsearch=0;phase=1")).unwrap();
        assert_eq!(off.games[0].labels[&0].value, None);
        assert_eq!(off.games[0].labels[&0].verdict(off.games[0].labels[&0].made_in_file()), Verdict::NoScores);
    }

    /// SHARD relabeled at 32/320: the gap at decision 0 shrinks to 0.1.
    fn relabeled() -> String {
        SHARD.replace("16/160", "32/320").replace("0:0.5000;1:-0.2500", "0:0.2000;1:0.1000")
    }

    fn attach(second: &str) -> Result<Game> {
        let mut g = parse_shard(SHARD).unwrap().games.remove(0);
        attach_game(&mut g, &parse_shard(second).unwrap().games[0]).map(|()| g)
    }

    #[test]
    fn a_second_labeling_scores_the_firsts_best_line_against_the_move_made() {
        let g = attach(&relabeled()).unwrap();
        assert_eq!(g.second.as_deref(), Some("32/320/10"));
        assert!((g.labels[&0].second_gap(g.labels[&0].made_in_file()).unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(g.labels[&2].second_gap(g.labels[&2].made_in_file()), None, "the move made has no score");
        // The second may prefer the move made: the gap is then negative.
        let g = attach(&relabeled().replace("1:0.1000", "1:0.6000")).unwrap();
        assert!((g.labels[&0].second_gap(g.labels[&0].made_in_file()).unwrap() + 0.4).abs() < 1e-6);
    }

    #[test]
    fn a_second_labeling_of_anything_else_is_refused() {
        let r = relabeled();
        for (from, to, why) in [
            ("32/320", "16/160", "its own budget"),
            ("1,0,2", "1,1,2", "moves differ"),
            ("3\twin\t1\t2.50\t1,0,2", "2\twin\t1\t2.50\t1,0", "ends at 2 moves"),
            ("0:0.1000;p2:0.0000", "p2:0.0000;0:0.1000", "different candidates"),
            ("lab\tfield:7:20\t1\t", "lab\tfield:7:20\t9\t", "different decisions"),
        ] {
            assert!(r.contains(from), "{from}");
            let e = format!("{:#}", attach(&r.replace(from, to)).unwrap_err());
            assert!(e.contains(why), "{from} -> {to}: {e}");
        }
    }

    #[test]
    fn a_labeling_the_clock_stopped_covers_the_moves_it_reached() {
        let cut = relabeled()
            .replace("3\twin\t1\t2.50\t1,0,2", "2\twall\t-\t2.50\t1,0")
            .replace("lab\tfield:7:20\t2\t1\t1\t3\t2\t0.1000\t0:0.1000;p2:0.0000\n", "");
        let g = attach(&cut).unwrap();
        assert!(g.labels[&1].second.is_some() && g.labels[&2].second.is_none());
    }

    #[test]
    fn a_directory_is_searched_by_key_and_seed_past_its_sidecars() {
        let dir = std::env::temp_dir().join(format!("arcana-inspect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0.tsv"), relabeled().replace("\t99\t", "\t98\t")).unwrap();
        std::fs::write(dir.join("1.tsv"), relabeled()).unwrap();
        std::fs::write(dir.join("1.tsv.ok"), "not a shard").unwrap();
        let mut games = parse_shard(SHARD).unwrap().games;
        let found = attach_second(&mut games, &dir);
        games[0].second = None;
        games[0].engine_seed = 5;
        let none = attach_second(&mut games, &dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found.unwrap(), 1);
        assert!(none.is_err(), "the same key from another seed is another game");
    }

    #[test]
    fn a_malformed_row_is_an_error_naming_its_line() {
        for (from, to) in [("1,0,2", "1,0"), ("\t99\t", "\tx\t"), ("1:-0.2500", "1:NaN"), ("\twin\t", "\twon\t")] {
            let e = format!("{:#}", parse_shard(&SHARD.replace(from, to)).unwrap_err());
            assert!(e.contains("line "), "{from} -> {to}: {e}");
        }
    }
}
