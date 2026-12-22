// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! `arcana inspect`: step through recorded games with the teacher's scores
//! beside the moves made. Read-only: it reads finished files and replays them
//! on this build's engine, and never runs inside a training or cluster job.

mod corpus;
mod decisions;
mod rank;
mod timeline;
mod ui;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use anyhow::{bail, ensure, Context, Result};
use arcana_ai::deck_corpus::{decks_from_dir, field_decks, playable_decks};
use arcana_core::registry::CardRegistry;
use arcana_core::types::CardId;

use corpus::{DeckSource, Game, Verdict};
use timeline::Timeline;

pub const USAGE: &str = "\
usage: arcana inspect [options] <shard.tsv | record.json>...
  --game KEY       open at this game (as field:7:20)
  --second PATH    a second labeling of the same games at another budget: a shard, or a directory of them
  --rank           rank the disagreements of every game (needs --second), print a report, and exit
  --top N          how many single decisions --rank prints (default 30)
  --out FILE       with --rank, also write every disagreement of 0.10 or more at both budgets, tab-separated
  --check          replay every game, print one row each, and exit
  --jobs N         threads for --check and --rank (default 4)
  --decks DIR      the decklists holding PI/ (default $KAGGLE_DECKS)
  --manifest FILE  the field's manifest (default $CORPUS_MANIFEST, then docs/a2-field/manifest-PI.csv)
  --capsule DIR    the capsule's decks (default $CAPSULE_DIR, then docs/capsule-pioneer/seeds)";

#[derive(Debug, Default)]
struct Options {
    files: Vec<PathBuf>,
    game: Option<String>,
    second: Option<PathBuf>,
    check: bool,
    rank: bool,
    top: usize,
    out: Option<PathBuf>,
    jobs: usize,
    decks: Option<PathBuf>,
    manifest: Option<PathBuf>,
    capsule: Option<PathBuf>,
}

fn parse_args(args: &[String]) -> Result<Options> {
    let mut o = Options { jobs: 4, top: 30, ..Default::default() };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().with_context(|| format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--check" => o.check = true,
            "--rank" => o.rank = true,
            "--top" => o.top = value()?.parse().context("--top must be a number")?,
            "--out" => o.out = Some(value()?.into()),
            "--second" => o.second = Some(value()?.into()),
            "--game" => o.game = Some(value()?),
            "--jobs" => o.jobs = value()?.parse::<usize>().context("--jobs must be a number")?.max(1),
            "--decks" => o.decks = Some(value()?.into()),
            "--manifest" => o.manifest = Some(value()?.into()),
            "--capsule" => o.capsule = Some(value()?.into()),
            f if f.starts_with('-') => bail!("unknown option {f}\n{USAGE}"),
            f => o.files.push(f.into()),
        }
    }
    ensure!(!o.files.is_empty(), "{USAGE}");
    ensure!(!o.rank || o.second.is_some(), "--rank needs --second: at one budget most gaps are noise");
    ensure!(!(o.rank && o.check), "--rank and --check are separate runs");
    Ok(o)
}

/// A named deck list.
struct Decks(Vec<(String, Vec<CardId>)>);

/// The decks the loaded games play, by the source that names them.
struct DeckBook { field: Decks, capsule: Decks }

impl DeckBook {
    /// Load only the sources `games` use.
    fn load(o: &Options, games: &[Game], reg: &CardRegistry) -> Result<DeckBook> {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let mut book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        if games.iter().any(|g| matches!(g.decks, DeckSource::Field(_))) {
            let dir = o.decks.clone().or_else(|| env("KAGGLE_DECKS"))
                .context("the field's games need its decklists: pass --decks DIR or set KAGGLE_DECKS")?;
            let manifest = o.manifest.clone().or_else(|| env("CORPUS_MANIFEST"))
                .unwrap_or_else(|| "docs/a2-field/manifest-PI.csv".into());
            let text = std::fs::read_to_string(&manifest)
                .with_context(|| format!("reading the field's manifest {}", manifest.display()))?;
            let loaded = read_decks(&dir.join("PI"), reg)?;
            let decks = field_decks(playable_decks(&loaded, 60, 60), &text)
                .map_err(|why| anyhow::anyhow!("the manifest's field cannot be played: {why}"))?;
            book.field = Decks(decks.into_iter().map(|d| (d.name, d.cards)).collect());
        }
        if games.iter().any(|g| matches!(g.decks, DeckSource::Capsule(_))) {
            let dir = o.capsule.clone().or_else(|| env("CAPSULE_DIR"))
                .unwrap_or_else(|| "docs/capsule-pioneer/seeds".into());
            let decks = playable_decks(&read_decks(&dir, reg)?, 60, 60);
            ensure!(decks.len() == 5, "{}: {} playable decks, not the capsule's five", dir.display(), decks.len());
            book.capsule = Decks(decks.into_iter().map(|d| (d.name, d.cards)).collect());
        }
        Ok(book)
    }

    /// The two seats' deck names and cards.
    fn seats(&self, s: &DeckSource) -> Result<([String; 2], Vec<Vec<CardId>>)> {
        let (decks, seats) = match s {
            DeckSource::Inline(d) => return Ok((["deck 0".into(), "deck 1".into()], d.clone())),
            DeckSource::Field(s) => (&self.field, s),
            DeckSource::Capsule(s) => (&self.capsule, s),
        };
        let get = |i: usize| decks.0.get(i).with_context(|| format!("no deck {i} of {}", decks.0.len()));
        let (a, b) = (get(seats[0])?, get(seats[1])?);
        Ok(([a.0.clone(), b.0.clone()], vec![a.1.clone(), b.1.clone()]))
    }
}

fn read_decks(dir: &Path, reg: &CardRegistry) -> Result<Vec<arcana_ai::deck_corpus::LoadedDeck>> {
    decks_from_dir(dir, "PI", reg).with_context(|| format!("reading decklists in {}", dir.display()))
}

pub fn run(args: &[String]) -> Result<()> {
    let o = parse_args(args)?;
    let mut games = Vec::new();
    let mut unfinished = 0;
    for f in &o.files {
        let l = corpus::load(f)?;
        games.extend(l.games);
        unfinished += l.unfinished;
    }
    if let Some(k) = &o.game {
        ensure!(games.iter().any(|g| &g.key == k), "no finished game {k} in the files");
    }
    ensure!(!games.is_empty(), "no finished games in the files ({unfinished} unfinished)");
    if let Some(p) = &o.second {
        let n = corpus::attach_second(&mut games, p)?;
        eprintln!("second labels cover {n} of {} games", games.len());
    }
    let reg = arcana_cards::build_catalog();
    let book = DeckBook::load(&o, &games, &reg)?;
    if o.check || o.rank {
        if let Some(k) = &o.game {
            games.retain(|g| &g.key == k);
        }
        timeline::install_quiet_hook();
    }
    if o.rank {
        return rank::report(&games, &book, &reg, o.jobs, o.top, o.out.as_deref());
    }
    if o.check {
        return check(&games, unfinished, &book, &reg, o.jobs);
    }
    let first = o.game.as_ref().and_then(|k| games.iter().position(|g| &g.key == k)).unwrap_or(0);
    ui::run(&games, first, &book, &reg, o.jobs)
}

/// Replay every game and print whether it still matches its record.
fn check(games: &[Game], unfinished: usize, book: &DeckBook, reg: &CardRegistry, jobs: usize) -> Result<()> {
    let matched = AtomicUsize::new(0);
    let out = Mutex::new(std::io::stdout());
    println!("game\tmoves\tmatched\tverdict");
    each_game(games, book, reg, jobs, false, |g, _, t| {
        let verdict = match &t.divergence {
            None => { matched.fetch_add(1, Ordering::Relaxed); "ok".to_string() }
            Some(d) => format!("diverged at {}: {}", d.decision, d.why.replace(['\n', '\t'], " ")),
        };
        use std::io::Write;
        Ok(writeln!(out.lock().unwrap(), "{}\t{}\t{}\t{verdict}", games[g].key, games[g].moves.len(), t.len())?)
    })?;
    let (mut agree, mut gap, mut unscored) = (0, 0, 0);
    for l in games.iter().flat_map(|g| g.labels.values()) {
        match l.verdict(l.made_in_file()) {
            Verdict::Agree => agree += 1,
            Verdict::Gap(_) => gap += 1,
            Verdict::Unscored => unscored += 1,
            Verdict::NoScores => {}
        }
    }
    println!("# {} of {} finished games replay to their recorded ending; {unfinished} unfinished games skipped",
        matched.into_inner(), games.len());
    println!("# labels: {agree} agree with the teacher, {gap} score below its best, {unscored} moves it did not score");
    let both: Vec<(f32, f32)> = games.iter().flat_map(|g| g.labels.values())
        .filter_map(|l| Some((match l.verdict(l.made_in_file()) { Verdict::Gap(g) => g, _ => return None }, l.second_gap(l.made_in_file())?))).collect();
    if games.iter().any(|g| g.second.is_some()) {
        for t in [0.05, 0.1, 0.2, 0.4] {
            let first: Vec<_> = both.iter().filter(|g| g.0 >= t).collect();
            println!("# gaps of {t:.2} or more: {} at the first budget; the second favors the same line in {}, by as much in {}",
                first.len(), first.iter().filter(|g| g.1 > 0.0).count(), first.iter().filter(|g| g.1 >= t).count());
        }
    }
    Ok(())
}

/// Replay every game on `jobs` threads and hand each to `f` with its index and
/// deck names, in no order. `list` is [`Timeline::replay`]'s.
fn each_game(
    games: &[Game], book: &DeckBook, reg: &CardRegistry, jobs: usize, list: bool,
    f: impl Fn(usize, &[String; 2], Timeline) -> Result<()> + Sync,
) -> Result<()> {
    let seats: Vec<_> = games.iter().map(|g| book.seats(&g.decks)).collect::<Result<_>>()?;
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..jobs.min(games.len())).map(|_| {
            // Deep boards recurse further than a spawned thread's 2 MiB.
            std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, || -> Result<()> {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(g) = games.get(k) else { return Ok(()) };
                    f(k, &seats[k].0, Timeline::replay(g, seats[k].1.clone(), reg, list))?;
                }
            })
        }).collect::<std::io::Result<_>>()?;
        for w in workers {
            w.join().map_err(|_| anyhow::anyhow!("a replay thread panicked"))??;
        }
        Ok(())
    })
}
