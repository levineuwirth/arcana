// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! `luck`: play bot games between two lists and price each game's deal and
//! each draw for the turn ([`arcana_ai::drawluck`], roadmap A2.7). One row a
//! game and one a priced draw, then what the luck removes from the results'
//! variance, and what each card was worth when it came.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use arcana_ai::drawluck::{deal_value, mean_and_error, play_and_score, removed_by_two, summarize, Budget, GameLuck, Summary};
use arcana_ai::search::{MaterialValue, StatePolicy, ValueMcPolicy};
use arcana_core::registry::CardRegistry;
use arcana_core::types::{CardId, PlayerId};

const USAGE: &str = "usage: arcana luck --deck0 FILE --deck1 FILE --seed BASE [--games N] [--bot easy|normal|hard] \
[--rollouts N] [--cap N] [--deals N] [--jobs N] [--out FILE]";

/// The steps a game may take before it is left undecided.
const MAX_STEPS: u32 = 4000;

const FLAGS: &[&str] = &["--deck0", "--deck1", "--seed", "--games", "--bot", "--rollouts", "--cap", "--deals", "--jobs", "--out"];

/// The arguments as names and values. A name this command does not have, a
/// name with no value and a name given twice are refused: a misspelled
/// setting would otherwise run at its default and say nothing.
fn flags(args: &[String]) -> Result<BTreeMap<&str, &str>> {
    let mut map = BTreeMap::new();
    for pair in args.chunks(2) {
        let name = pair[0].as_str();
        if !FLAGS.contains(&name) { bail!("unknown argument {name:?}\n{USAGE}"); }
        let Some(value) = pair.get(1).filter(|v| !v.starts_with("--")) else { bail!("{name} takes a value\n{USAGE}") };
        if map.insert(name, value.as_str()).is_some() { bail!("{name} is given twice"); }
    }
    Ok(map)
}

fn number<T: std::str::FromStr>(flags: &BTreeMap<&str, &str>, name: &str, default: T) -> Result<T> {
    match flags.get(name) {
        Some(s) => s.parse().ok().with_context(|| format!("{name} takes a number, not {s:?}")),
        None => Ok(default),
    }
}

/// A list file's maindeck as the engine takes it. A list with a maindeck
/// card the catalog lacks, or a line that could not be read, is refused: a
/// deck short of cards is another deck. The sideboard is not played.
fn read_deck(path: &str, reg: &CardRegistry) -> Result<(String, Vec<CardId>)> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let parsed = arcana_core::deck::parse_deck_text(&text, reg);
    if !parsed.skipped.is_empty() {
        bail!("{path}: lines that are not a card: {}", parsed.skipped.join(" | "));
    }
    if parsed.missing_main() > 0 {
        let side = |name: &str| parsed.unresolved_sideboard.iter().find(|(n, _)| n == name).map(|(_, c)| *c).unwrap_or(0);
        let names: Vec<String> = parsed.unresolved.iter()
            .filter_map(|(n, c)| Some(c.saturating_sub(side(n))).filter(|&main| main > 0).map(|main| format!("{main} {n}")))
            .collect();
        bail!("{path}: not in the catalog: {}", names.join(", "));
    }
    let deck: Vec<CardId> = parsed.main.iter().flat_map(|&(id, n)| std::iter::repeat(id).take(n as usize)).collect();
    if deck.is_empty() { bail!("{path}: no maindeck cards"); }
    let name = if parsed.name.is_empty() { path.to_string() } else { parsed.name };
    Ok((name, deck))
}

/// The web bot's search at a difficulty (`GameCore::bot_policy`), on the
/// balanced leaf: rolled out from worlds sampled from what its seat sees.
fn bot(kind: &str, seed: u64, decks: &[Vec<CardId>]) -> Result<ValueMcPolicy> {
    let (rollouts, cap, candidates) = match kind {
        "easy" => (2, 15, 6),
        "normal" => (6, 25, 10),
        "hard" => (20, 40, 16),
        other => bail!("unknown bot {other:?} (easy|normal|hard)"),
    };
    Ok(ValueMcPolicy::sampled_with_budget(Box::new(MaterialValue), seed ^ 0xA5EED, rollouts, cap, candidates, decks.to_vec()))
}

fn card_name(reg: &CardRegistry, id: CardId) -> String {
    reg.get(id).and_then(|d| reg.interner().resolve(d.name)).map(str::to_string).unwrap_or_else(|| format!("card {id}"))
}

/// One finished game's rows.
fn rows(i: usize, seed: u64, game: &GameLuck, baseline: f32, seconds: f64, reg: &CardRegistry) -> String {
    let outcome = game.outcome().map(|o| format!("{o}")).unwrap_or_else(|| "undecided".into());
    let mut out = format!(
        "game\t{i}\t{seed}\t{}\t{outcome}\t{}\t{}\t{:.4}\t{:.4}\t{:.4}\t{:.4}\t{}\t{}\t{}\t{}\t{seconds:.1}\n",
        game.first, game.turns, game.steps, game.opening, baseline, game.opening - baseline, game.draw_luck(),
        game.draws.len(), game.known, game.unclean, game.elsewhere);
    for d in &game.draws {
        let copies = d.could.iter().find(|c| c.0 == d.card).map(|c| c.1).unwrap_or(0);
        let library: u32 = d.could.iter().map(|c| c.1).sum();
        out.push_str(&format!(
            "draw\t{i}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{:.4}\t{}\t{copies}\t{library}\n",
            d.turn, d.player, card_name(reg, d.card), d.value, d.mean, d.luck(), d.could.len()));
    }
    out
}

/// What a panic said.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload.downcast_ref::<&str>().map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no message".into());
    text.replace(['\t', '\n'], " ")
}

/// The average start for the two lists, to seat 0, with `first` going first
/// ([`arcana_ai::drawluck::matchup_value`]), its deals shared among `jobs`
/// threads and summed in their own order, so the threads do not change it.
fn baseline(decks: &[Vec<CardId>], reg: &CardRegistry, first: PlayerId, cap: u32, deals: u32, seed: u64, jobs: usize) -> (f32, f32) {
    let next = AtomicUsize::new(0);
    let mut values = vec![0.0f32; deals as usize];
    let parts: Vec<Vec<(usize, f32)>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..jobs.min(deals as usize)).map(|_| scope.spawn(|| {
            let mut mine = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= deals as usize { break mine; }
                mine.push((i, deal_value(decks, reg, first, cap, seed, i as u32)));
            }
        })).collect();
        workers.into_iter().map(|w| w.join().expect("a baseline deal panicked")).collect()
    });
    for (i, v) in parts.into_iter().flatten() { values[i] = v; }
    mean_and_error(&values)
}

fn say(label: &str, s: Option<Summary>) {
    let Some(s) = s else { println!("{label}: too few decided games"); return };
    println!(
        "{label}: mean {:+.4} (standard error {:.4}); removes {:.1}% of the results' variance at a slope of {:.2}; \
subtracted as it is, the variance is {:.3} of {:.3}",
        s.mean_luck, s.se_luck, 100.0 * s.removed, s.slope, s.var_less_luck, s.var_outcome);
}

pub fn run(args: &[String]) -> Result<()> {
    let args = flags(args)?;
    let (Some(path0), Some(path1)) = (args.get("--deck0"), args.get("--deck1")) else { bail!("{USAGE}") };
    // No default: a base that another run has used gives the same games.
    let base: u64 = args.get("--seed").context(USAGE)?.parse().ok().context("--seed takes a number")?;
    let games: usize = number(&args, "--games", 20)?;
    let kind = args.get("--bot").copied().unwrap_or("normal").to_string();
    let default = Budget::default();
    let budget = Budget { rollouts: number(&args, "--rollouts", default.rollouts)?, cap: number(&args, "--cap", default.cap)? };
    // One playout a deal: at 8,000 the baseline's error is half that of the
    // mean deal luck of 300 games, which it is read against.
    let deals: u32 = number(&args, "--deals", 8000)?;
    let jobs: usize = number(&args, "--jobs", 4)?;
    if games == 0 || jobs == 0 || budget.rollouts == 0 || deals == 0 { bail!("--games, --jobs, --rollouts and --deals are at least 1"); }

    let reg = arcana_cards::build_catalog();
    let (name0, deck0) = read_deck(path0, &reg)?;
    let (name1, deck1) = read_deck(path1, &reg)?;
    let decks = vec![deck0, deck1];
    bot(&kind, 0, &decks)?;

    let mut out: Box<dyn std::io::Write + Send> = match args.get("--out") {
        Some(path) => Box::new(std::fs::File::create(path).with_context(|| format!("creating {path}"))?),
        None => Box::new(std::io::stdout()),
    };
    writeln!(out, "# luck: seat 0 {name0} ({} cards), seat 1 {name1} ({} cards); bot {kind}; base seed {base}; {games} games; \
{} playouts of {} steps a position; {deals} deals a baseline", decks[0].len(), decks[1].len(), budget.rollouts, budget.cap)?;
    writeln!(out, "# game\tindex\tseed\tfirst\toutcome\tturns\tsteps\topening\tbaseline\tdeal_luck\tdraw_luck\tpriced\tknown\tunclean\telsewhere\tseconds")?;
    writeln!(out, "# draw\tindex\tturn\tplayer\tcard\tvalue\tmean\tluck\tdistinct\tcopies\tunplaced")?;

    // The average start, whoever goes first: what a game's own start is read against.
    let started = Instant::now();
    let baselines: Vec<(f32, f32)> = (0..2)
        .map(|first| baseline(&decks, &reg, first as PlayerId, budget.cap, deals, base ^ (0xBA5E + first as u64), jobs))
        .collect();
    for (first, (mean, se)) in baselines.iter().enumerate() {
        writeln!(out, "# baseline\t{first}\t{mean:.4}\t{se:.4}")?;
    }
    eprintln!("baselines in {:.0} s", started.elapsed().as_secs_f64());

    let next = AtomicUsize::new(0);
    let out = Mutex::new(out);
    let done: Mutex<Vec<(usize, GameLuck)>> = Mutex::new(Vec::new());
    let failed = AtomicUsize::new(0);
    let broken: Mutex<Option<std::io::Error>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..jobs.min(games) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                // Rows that cannot be written are a run that cannot be kept.
                if i >= games || broken.lock().unwrap_or_else(|e| e.into_inner()).is_some() { break; }
                let seed = base + i as u64;
                let first = (i % 2) as PlayerId;
                let clock = Instant::now();
                // A panic is a fault in the engine or a card: one game is
                // lost to it, and said, not the run.
                let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut a = bot(&kind, seed * 2 + 1, &decks).expect("checked above");
                    let mut b = bot(&kind, seed * 2 + 2, &decks).expect("checked above");
                    let mut seats: [&mut dyn StatePolicy; 2] = [&mut a, &mut b];
                    play_and_score(decks.clone(), &reg, seed, first, &mut seats, MAX_STEPS, budget)
                }));
                let seconds = clock.elapsed().as_secs_f64();
                let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
                let written = match played {
                    Ok(game) => {
                        let text = rows(i, seed, &game, baselines[first as usize].0, seconds, &reg);
                        let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
                        done.push((i, game));
                        eprintln!("game {i} done ({} of {games}), {seconds:.0} s", done.len() + failed.load(Ordering::Relaxed));
                        out.write_all(text.as_bytes()).and_then(|_| out.flush())
                    }
                    Err(payload) => {
                        failed.fetch_add(1, Ordering::Relaxed);
                        let why = panic_text(payload.as_ref());
                        eprintln!("game {i} (seed {seed}) panicked: {why}");
                        writeln!(out, "failed\t{i}\t{seed}\t{first}\t{why}").and_then(|_| out.flush())
                    }
                };
                if let Err(e) = written {
                    broken.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(e);
                }
            });
        }
    });
    if let Some(e) = broken.into_inner().unwrap_or_else(|e| e.into_inner()) {
        bail!("writing the rows: {e}");
    }

    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|g| g.0);
    let decided: Vec<(f32, f32, f32)> = done.iter()
        .filter_map(|(_, g)| Some((g.outcome()?, g.opening - baselines[g.first as usize].0, g.draw_luck())))
        .collect();
    println!("{} games, {} decided, {} panicked, in {:.0} s", games, decided.len(), failed.load(Ordering::Relaxed), started.elapsed().as_secs_f64());
    let draws: usize = done.iter().map(|g| g.1.draws.len()).sum();
    let known: u32 = done.iter().map(|g| g.1.known).sum();
    let unclean: u32 = done.iter().map(|g| g.1.unclean).sum();
    let elsewhere: u32 = done.iter().map(|g| g.1.elsewhere).sum();
    println!("draws for the turn: {draws} priced, {known} of a card its player could place, {unclean} set aside; {elsewhere} cards drawn otherwise and not priced");
    say("the deal", summarize(&decided.iter().map(|d| (d.0, d.1)).collect::<Vec<_>>()));
    say("the draws", summarize(&decided.iter().map(|d| (d.0, d.2)).collect::<Vec<_>>()));
    say("both, summed", summarize(&decided.iter().map(|d| (d.0, d.1 + d.2)).collect::<Vec<_>>()));
    match removed_by_two(&decided) {
        Some((deal, draws, removed)) => println!(
            "both, each on its own scale: removes {:.1}% of the results' variance at {deal:.2} of the deal and {draws:.2} of the draws",
            100.0 * removed),
        None => println!("both, each on its own scale: not determined by these games"),
    }
    // Leaving out the games that did not end selects on how they went, and
    // the luck of those kept need not average zero. Say it over all of them.
    if decided.len() < done.len() {
        let every = |f: &dyn Fn(&GameLuck) -> f32| mean_and_error(&done.iter().map(|g| f(&g.1)).collect::<Vec<_>>());
        let (deal, draws) = (every(&|g| g.opening - baselines[g.first as usize].0), every(&|g| g.draw_luck()));
        println!("over all {} games that were played to their end or to the step cap: the deal mean {:+.4} (standard error {:.4}), the draws mean {:+.4} ({:.4})",
            done.len(), deal.0, deal.1, draws.0, draws.1);
    }

    // What each card was worth when it came, to the player who drew it.
    let mut cards: BTreeMap<(PlayerId, String), Vec<f64>> = BTreeMap::new();
    for (_, g) in &done {
        for d in &g.draws {
            cards.entry((d.player, card_name(&reg, d.card))).or_default().push(d.luck() as f64);
        }
    }
    let mut table: Vec<(PlayerId, String, usize, f64, f64)> = cards.into_iter().map(|((p, name), l)| {
        let n = l.len() as f64;
        let mean = l.iter().sum::<f64>() / n;
        let se = if l.len() > 1 { (l.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0) / n).sqrt() } else { f64::NAN };
        (p, name, l.len(), mean, se)
    }).collect();
    table.sort_by(|a, b| a.0.cmp(&b.0).then(b.3.total_cmp(&a.3)));
    println!("seat\tcard\tdrawn\tmean worth\tstandard error");
    for (p, name, n, mean, se) in table {
        println!("{p}\t{name}\t{n}\t{mean:+.4}\t{se:.4}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcana_ai::drawluck::Draw;
    use arcana_core::state::GameResult;

    fn columns(line: &str) -> usize { line.split('\t').count() }

    #[test]
    fn a_list_is_read_whole_or_refused() {
        let reg = arcana_cards::build_catalog();
        let dir = std::env::temp_dir().join(format!("arcana-luck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.txt");
        std::fs::write(&good, "About\nName Two Colors\nDeck\n3 Forest\n2 Mountain\n").unwrap();
        let (name, deck) = read_deck(good.to_str().unwrap(), &reg).unwrap();
        assert_eq!(name, "Two Colors");
        assert_eq!(deck.len(), 5);
        assert_eq!(deck.iter().filter(|&&c| card_name(&reg, c) == "Forest").count(), 3);
        let bad = dir.join("bad.txt");
        std::fs::write(&bad, "Deck\n3 Forest\n2 No Such Card Anywhere\n").unwrap();
        let err = read_deck(bad.to_str().unwrap(), &reg).unwrap_err().to_string();
        assert!(err.contains("2 No Such Card Anywhere"), "{err}");
        assert!(!err.contains("Forest"));
        assert!(read_deck(dir.join("none.txt").to_str().unwrap(), &reg).is_err());
        // A card missing from the sideboard alone is no card missing from
        // the deck that is played; a line that is no card is refused.
        let side = dir.join("side.txt");
        std::fs::write(&side, "Deck\n3 Forest\nSideboard\n2 No Such Card Anywhere\n").unwrap();
        assert_eq!(read_deck(side.to_str().unwrap(), &reg).unwrap().1.len(), 3);
        // Missing from both, the error names what the deck itself lacks.
        let both = dir.join("both.txt");
        std::fs::write(&both, "Deck\n3 Forest\n1 Not A Main Card\nSideboard\n2 No Such Card Anywhere\n1 Not A Main Card\n").unwrap();
        let err = read_deck(both.to_str().unwrap(), &reg).unwrap_err().to_string();
        assert!(err.contains("1 Not A Main Card") && !err.contains("No Such Card Anywhere"), "{err}");
        let torn = dir.join("torn.txt");
        std::fs::write(&torn, "Deck\n3 Forest\nfour Mountain\n").unwrap();
        let err = read_deck(torn.to_str().unwrap(), &reg).unwrap_err().to_string();
        assert!(err.contains("four Mountain"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_game_is_one_row_and_a_row_for_each_priced_draw() {
        let reg = arcana_cards::build_catalog();
        let forest = reg.card_id_by_name("Forest").expect("Forest");
        let mountain = reg.card_id_by_name("Mountain").expect("Mountain");
        let draw = |player, value: f32| Draw {
            turn: 2, player, card: forest, value, mean: 0.10,
            could: vec![(forest, 3, value), (mountain, 2, 0.0)],
        };
        let game = GameLuck {
            first: 1, result: Some(GameResult::Win(0)), turns: 9, steps: 140, opening: 0.25,
            draws: vec![draw(0, 0.30), draw(1, 0.50)], known: 1, unclean: 0, elsewhere: 2,
        };
        let text = rows(4, 77, &game, 0.05, 1.5, &reg);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        // Seat 0's draw counts for it and seat 1's against: 0.20 - 0.40.
        assert_eq!(lines[0], "game\t4\t77\t1\t1\t9\t140\t0.2500\t0.0500\t0.2000\t-0.2000\t2\t1\t0\t2\t1.5");
        assert_eq!(lines[1], "draw\t4\t2\t0\tForest\t0.3000\t0.1000\t0.2000\t2\t3\t5");
        // The rows have the columns their headers name.
        assert_eq!(columns(lines[0]), 16);
        assert_eq!(columns(lines[1]), 11);
        let undecided = GameLuck { result: None, draws: Vec::new(), ..game };
        assert!(rows(0, 1, &undecided, 0.0, 0.0, &reg).starts_with("game\t0\t1\t1\tundecided\t"));
    }

    #[test]
    fn an_argument_it_does_not_have_is_refused() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let ok = args("--deck0 a --deck1 b --seed 5 --jobs 2");
        let read = flags(&ok).unwrap();
        assert_eq!((read["--deck0"], read["--seed"]), ("a", "5"));
        assert_eq!(number::<usize>(&read, "--jobs", 4).unwrap(), 2);
        assert_eq!(number::<usize>(&read, "--games", 20).unwrap(), 20);
        for (bad, why) in [
            ("--deck0 a --seeed 5", "unknown argument"),
            ("--deck0 a --out", "--out takes a value"),
            ("--out --jobs 2", "--out takes a value"),
            ("--jobs 2 --jobs 3", "given twice"),
            ("luck --deck0 a", "unknown argument"),
        ] {
            let err = flags(&args(bad)).unwrap_err().to_string();
            assert!(err.contains(why), "{bad}: {err}");
        }
        assert!(number::<usize>(&flags(&args("--jobs two")).unwrap(), "--jobs", 4).is_err());
        assert_eq!(panic_text(&"a\tb\nc"), "a b c");
        assert_eq!(panic_text(&String::from("said")), "said");
    }

    #[test]
    fn the_baseline_does_not_depend_on_the_threads() {
        let reg = arcana_cards::build_catalog();
        let decks = vec![arcana_ai::deckeval::sample_deck(&reg, 7), arcana_ai::deckeval::sample_deck(&reg, 11)];
        let one = baseline(&decks, &reg, 0, 30, 12, 9, 1);
        assert_eq!(one, baseline(&decks, &reg, 0, 30, 12, 9, 5));
        assert_eq!(one, arcana_ai::drawluck::matchup_value(&decks, &reg, 0, 30, 12, 9));
        assert_ne!(one, baseline(&decks, &reg, 1, 30, 12, 9, 5), "who goes first is part of it");
    }

    #[test]
    fn the_bots_are_the_web_bots_three() {
        let reg = arcana_cards::build_catalog();
        let deck = arcana_ai::deckeval::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];
        for kind in ["easy", "normal", "hard"] {
            assert!(bot(kind, 1, &decks).unwrap().is_sampled(), "{kind} sees only what its seat sees");
        }
        assert!(bot("snappy", 1, &decks).is_err());
    }
}
