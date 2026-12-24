// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Load real decklists into the gauntlet and report catalog coverage.
//!
//! The bridge from an external decklist corpus (MTGTop8 / Topdeck / any source
//! that can emit `N CardName` lines) to the [`crate::deckeval_runner`] gauntlet.
//! It is deliberately SOURCE-AGNOSTIC: every source reduces to Arena/MTGO list
//! text, which [`arcana_core::deck::parse_deck_text`] already parses (set-code
//! stripping, `4x` counts, DFC/split `A // B` fallback), collecting names it
//! can't resolve in [`arcana_core::deck::ParsedDeck::unresolved`].
//!
//! That `unresolved` field is the whole point: our catalog implements ~20.5k of
//! ~30.9k real cards, so a real list is only playable if EVERY maindeck name
//! resolves. [`coverage_report`] tallies the resolve rate per format so we can
//! pick the best-covered formats (eternal/older formats fare worse — reserved-
//! list and unimplemented staples), and [`playable_decks`] hands the fully-
//! covered, size-valid lists to the gauntlet as [`Deck`]s.
//!
//! NOTE — maindeck-only / coverage ≠ fidelity: today's source (the MTGTop8
//! converter) emits MAINDECKS only, and `unresolved` is tracked over the whole
//! list. A future source that includes sideboards would need unresolved tracked
//! per section, so a sideboard miss can't disqualify a playable maindeck. Also,
//! "resolves" is not "faithful" — some registered cards are approximated (see
//! `docs/gauntlet-results/approximated-cards.txt`); a per-deck fidelity score is
//! a planned addition.
//!
//! A source-specific adapter (e.g. Kaggle MTGTop8 CSV → `(name, format, text)`)
//! slots in on top; this module is everything downstream of that.

use std::collections::HashMap;

use arcana_core::deck::{parse_deck_text, ParsedDeck};
use arcana_core::registry::CardRegistry;

use crate::deckeval::Deck;

// =============================================================================
// Loaded deck
// =============================================================================

/// A real decklist parsed against the catalog, retaining its format tag and the
/// names that didn't resolve (the per-deck coverage signal).
#[derive(Clone, Debug)]
pub struct LoadedDeck {
    /// Stable source identifier, usually the decklist file stem.
    pub source_id: String,
    /// Human-facing deck name, usually the archetype from an `About/Name` header.
    pub name: String,
    pub format: String,
    pub parsed: ParsedDeck,
}

impl LoadedDeck {
    /// Maindeck cards counting copies (resolved only — `parse_deck_text` drops
    /// unresolved names from `main`).
    pub fn main_count(&self) -> u32 {
        self.parsed.main.iter().map(|(_, c)| c).sum()
    }

    /// Unresolved (missing-from-catalog) maindeck names, counting copies.
    pub fn unresolved_count(&self) -> u32 {
        self.parsed.unresolved.iter().map(|(_, c)| c).sum()
    }

    /// True when every maindeck name resolved against the catalog.
    pub fn fully_covered(&self) -> bool {
        self.parsed.unresolved.is_empty()
    }

    /// Coverage fraction by card count: resolved / (resolved + unresolved), in
    /// `[0, 1]` (1.0 for an empty list).
    pub fn coverage(&self) -> f32 {
        let resolved = self.main_count() as f32;
        let total = resolved + self.unresolved_count() as f32;
        if total == 0.0 {
            1.0
        } else {
            resolved / total
        }
    }

    /// True when fully covered AND maindeck size in `[min_main, max_main]`.
    pub fn is_playable(&self, min_main: u32, max_main: u32) -> bool {
        self.fully_covered() && (min_main..=max_main).contains(&self.main_count())
    }

    /// Flatten the maindeck into the [`Deck`] shape the gauntlet wants (a flat
    /// multiset of card ids). Only meaningful when [`Self::fully_covered`].
    pub fn to_deck(&self) -> Deck {
        let name = if self.source_id == self.name {
            self.name.clone()
        } else {
            format!("{} [{}]", self.name, self.source_id)
        };
        let mut cards = Vec::with_capacity(self.main_count() as usize);
        for (id, n) in &self.parsed.main {
            for _ in 0..*n {
                cards.push(*id);
            }
        }
        Deck { name, cards }
    }
}

/// Parse one real decklist (Arena/MTGO `N CardName` text) against the catalog.
pub fn load_deck(
    name: impl Into<String>,
    format: impl Into<String>,
    list_text: &str,
    reg: &CardRegistry,
) -> LoadedDeck {
    let source_id = name.into();
    let parsed = parse_deck_text(list_text, reg);
    // An `About`/`Name` header (e.g. the archetype) wins; the passed `name`
    // (file stem) is the fallback when the list carries no name.
    let name = if parsed.name.is_empty() {
        source_id.clone()
    } else {
        parsed.name.clone()
    };
    LoadedDeck {
        source_id,
        name,
        format: format.into(),
        parsed,
    }
}

/// Convenience: load every `*.txt` decklist in `dir` under one format tag (the
/// file stem is the deck name). Used by the `#[ignore]` gauntlet template; a
/// CSV/JSON source adapter calls [`load_deck`] directly instead.
pub fn decks_from_dir(
    dir: impl AsRef<std::path::Path>,
    format: &str,
    reg: &CardRegistry,
) -> std::io::Result<Vec<LoadedDeck>> {
    let mut out = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    entries.sort(); // deterministic order
    for path in entries {
        let text = std::fs::read_to_string(&path)?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("deck")
            .to_string();
        out.push(load_deck(name, format, &text, reg));
    }
    Ok(out)
}

// =============================================================================
// Coverage report
// =============================================================================

/// Per-format coverage of a corpus.
#[derive(Clone, Debug)]
pub struct FormatCoverage {
    pub format: String,
    pub decks: u32,
    /// Decks where every maindeck name resolved.
    pub fully_covered: u32,
    /// Mean per-deck coverage fraction (by card count).
    pub mean_coverage: f32,
    /// Decks that are fully covered AND maindeck size in `[min_main, max_main]`.
    pub playable: u32,
}

/// A per-format coverage roll-up plus the most-frequently-missing cards.
pub struct CoverageReport {
    pub formats: Vec<FormatCoverage>,
    /// Most-frequently-missing card names across the whole corpus, as
    /// `(name, total copies missing, #decks affected)`, sorted by #decks then
    /// copies, descending.
    pub top_missing: Vec<(String, u32, u32)>,
    pub min_main: u32,
    pub max_main: u32,
}

/// Roll up coverage over a corpus. `min_main`/`max_main` define a valid
/// maindeck size for the "playable" tally (e.g. `60..=60` for constructed).
pub fn coverage_report(decks: &[LoadedDeck], min_main: u32, max_main: u32) -> CoverageReport {
    // Per-format aggregation, insertion-ordered.
    let mut order: Vec<String> = Vec::new();
    let mut by_fmt: HashMap<String, (u32, u32, f32, u32)> = HashMap::new(); // decks, full, cov_sum, playable
    for d in decks {
        let e = by_fmt.entry(d.format.clone()).or_insert_with(|| {
            order.push(d.format.clone());
            (0, 0, 0.0, 0)
        });
        e.0 += 1;
        if d.fully_covered() {
            e.1 += 1;
        }
        e.2 += d.coverage();
        if d.is_playable(min_main, max_main) {
            e.3 += 1;
        }
    }
    let mut formats: Vec<FormatCoverage> = order
        .into_iter()
        .map(|f| {
            let (decks, full, cov_sum, playable) = by_fmt[&f];
            FormatCoverage {
                format: f,
                decks,
                fully_covered: full,
                mean_coverage: if decks == 0 { 0.0 } else { cov_sum / decks as f32 },
                playable,
            }
        })
        .collect();
    formats.sort_by(|a, b| b.decks.cmp(&a.decks));

    // Most-frequently-missing cards across the corpus.
    let mut missing: HashMap<String, (u32, u32)> = HashMap::new(); // copies, deck_count
    for d in decks {
        for (name, copies) in &d.parsed.unresolved {
            let e = missing.entry(name.clone()).or_insert((0, 0));
            e.0 += copies;
            e.1 += 1;
        }
    }
    let mut top_missing: Vec<(String, u32, u32)> =
        missing.into_iter().map(|(n, (c, d))| (n, c, d)).collect();
    top_missing.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0)));
    top_missing.truncate(25);

    CoverageReport {
        formats,
        top_missing,
        min_main,
        max_main,
    }
}

impl CoverageReport {
    /// Human-readable coverage table.
    pub fn format_table(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "coverage (playable = fully-covered & main in {}..={}):\n",
            self.min_main, self.max_main
        ));
        s.push_str(&format!(
            "{:>12} | {:>6} {:>10} {:>8} {:>9}\n",
            "format", "decks", "full-cover", "mean-cov", "playable"
        ));
        for f in &self.formats {
            s.push_str(&format!(
                "{:>12} | {:>6} {:>10} {:>7.1}% {:>9}\n",
                f.format,
                f.decks,
                f.fully_covered,
                f.mean_coverage * 100.0,
                f.playable
            ));
        }
        if !self.top_missing.is_empty() {
            s.push_str("top missing (name: copies / #decks):\n");
            for (name, copies, ndecks) in self.top_missing.iter().take(15) {
                s.push_str(&format!("  {name}: {copies} / {ndecks}\n"));
            }
        }
        s
    }
}

/// Filter a corpus to the gauntlet-ready decks: fully covered AND maindeck size
/// in `[min_main, max_main]`, converted to [`Deck`].
pub fn playable_decks(decks: &[LoadedDeck], min_main: u32, max_main: u32) -> Vec<Deck> {
    decks
        .iter()
        .filter(|d| d.is_playable(min_main, max_main))
        .map(|d| d.to_deck())
        .collect()
}

// =============================================================================
// Tests
// =============================================================================

/// The field a manifest pins (A2.2's `docs/a2-field/manifest-PI.csv`:
/// `index,name,source,sha256`), picked from `playable` by name, in the
/// manifest's order, so the decks' indices are the manifest's. A deck that
/// is playable and not in the manifest is left out: a new card that makes
/// more decks playable moves neither the field nor any index (A3's
/// Urborg made 66 more Pioneer decks playable). `Err` says why the field
/// cannot be played: a malformed manifest, an index out of line, a name it
/// lists twice, or a deck it lists that is not playable or is playable
/// twice. The field shards call this before any game. (The decklists'
/// digests are checked by `field.lsf`.)
pub fn field_decks(playable: Vec<Deck>, manifest_csv: &str) -> Result<Vec<Deck>, String> {
    let mut want: Vec<&str> = Vec::new();
    for (n, line) in manifest_csv.lines().enumerate().skip(1) {
        let fields: Vec<&str> = line.split(',').collect();
        let [index, name, _source, _sha] = fields[..] else {
            return Err(format!("manifest line {}: {} fields, not 4", n + 1, fields.len()));
        };
        if index != want.len().to_string() {
            return Err(format!("manifest line {}: index {index}, not {}", n + 1, want.len()));
        }
        if want.contains(&name) {
            return Err(format!("manifest line {}: {name} is listed twice", n + 1));
        }
        want.push(name);
    }
    let mut by_name: std::collections::HashMap<String, Deck> = std::collections::HashMap::new();
    for d in playable {
        if want.contains(&d.name.as_str()) && by_name.contains_key(&d.name) {
            return Err(format!("{} is playable twice", d.name));
        }
        by_name.insert(d.name.clone(), d);
    }
    let missing: Vec<&str> = want.iter().copied().filter(|n| !by_name.contains_key(*n)).collect();
    if !missing.is_empty() {
        return Err(format!("{} of the manifest's {} decks are not playable, first {}",
            missing.len(), want.len(), missing[0]));
    }
    Ok(want.iter().map(|n| by_name.remove(*n).expect("checked above")).collect())
}

/// The field shards' gate: with `CORPUS_MANIFEST` set, the manifest's field
/// ([`field_decks`]), panicking before any game when it cannot be played;
/// without it, every playable deck.
fn require_manifest(decks: Vec<Deck>) -> Vec<Deck> {
    match std::env::var("CORPUS_MANIFEST") {
        Ok(path) => {
            let text = std::fs::read_to_string(&path).expect("read CORPUS_MANIFEST");
            field_decks(decks, &text).unwrap_or_else(|why|
                panic!("the manifest's field cannot be played, so no game is played: {why}"))
        }
        Err(_) => decks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Cards confirmed present in the catalog (resolve via card_id_by_name).
    fn corpus(reg: &CardRegistry) -> Vec<LoadedDeck> {
        vec![
            load_deck(
                "burn",
                "modern",
                "Deck\n10 Lightning Bolt\n10 Counterspell\n40 Mountain\n",
                reg,
            ),
            load_deck(
                "elves",
                "modern",
                "Deck\n4 Llanowar Elves\n4 Thoughtseize\n52 Forest\n",
                reg,
            ),
            // Has a card our catalog lacks → not fully covered.
            load_deck(
                "fake",
                "legacy",
                "Deck\n4 Totally Fake Xyz\n56 Island\n",
                reg,
            ),
        ]
    }

    #[test]
    fn loads_and_reports_coverage() {
        let reg = arcana_cards::build_catalog();
        let decks = corpus(&reg);

        // Per-deck coverage.
        assert!(decks[0].fully_covered() && decks[1].fully_covered());
        assert!(!decks[2].fully_covered(), "fake-card deck should miss");
        assert_eq!(decks[0].main_count(), 60);
        assert_eq!(decks[2].unresolved_count(), 4);
        assert!((decks[2].coverage() - 56.0 / 60.0).abs() < 1e-4);

        let report = coverage_report(&decks, 60, 60);
        // modern (2 decks) sorts before legacy (1 deck).
        assert_eq!(report.formats[0].format, "modern");
        assert_eq!(report.formats[0].decks, 2);
        assert_eq!(report.formats[0].fully_covered, 2);
        assert_eq!(report.formats[0].playable, 2);
        let legacy = report.formats.iter().find(|f| f.format == "legacy").unwrap();
        assert_eq!(legacy.fully_covered, 0);
        assert_eq!(legacy.playable, 0);
        // The fake card tops the missing list.
        assert_eq!(report.top_missing[0].0, "Totally Fake Xyz");
        assert_eq!(report.top_missing[0].1, 4); // copies
        assert_eq!(report.top_missing[0].2, 1); // decks
        assert!(report.format_table().contains("modern"));
    }

    #[test]
    fn playable_decks_filters_and_flattens() {
        let reg = arcana_cards::build_catalog();
        let decks = corpus(&reg);
        let playable = playable_decks(&decks, 60, 60);
        // Only the two fully-covered 60-card decks survive.
        assert_eq!(playable.len(), 2);
        for d in &playable {
            assert_eq!(d.cards.len(), 60, "deck {} flattened to 60 cards", d.name);
        }
        // Size filter excludes a fully-covered but wrong-size deck.
        let small = load_deck("tiny", "modern", "Deck\n4 Lightning Bolt\n", &reg);
        assert!(small.fully_covered() && !small.is_playable(60, 60));
        assert_eq!(playable_decks(&[small], 60, 60).len(), 0);
    }

    #[test]
    fn deck_names_keep_source_id_when_header_renames_deck() {
        let reg = arcana_cards::build_catalog();
        let loaded = load_deck(
            "24148_368536",
            "pioneer",
            "About\nName Red Deck Wins\nDeck\n10 Lightning Bolt\n50 Mountain\n",
            &reg,
        );
        assert_eq!(loaded.source_id, "24148_368536");
        assert_eq!(loaded.name, "Red Deck Wins");
        assert_eq!(loaded.to_deck().name, "Red Deck Wins [24148_368536]");
    }

    /// Scan a converted corpus (base dir with per-format subdirs of `*.txt`)
    /// and print catalog coverage per format — the "which format is viable"
    /// measurement. Run:
    /// `KAGGLE_DECKS=/path cargo test -p arcana-ai --release coverage_scan -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn coverage_scan() {
        let base = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS to the corpus base dir");
        let reg = arcana_cards::build_catalog();
        let mut all = Vec::new();
        let mut subdirs: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            let fmt = sub.file_name().unwrap().to_str().unwrap().to_string();
            let decks = decks_from_dir(&sub, &fmt, &reg).unwrap();
            all.extend(decks);
        }
        let report = coverage_report(&all, 60, 60);
        println!("\n{}", report.format_table());
    }

    /// Load a real decklist corpus (`KAGGLE_DECKS/<CORPUS_FORMAT>/*.txt`), report
    /// coverage, then run the gauntlet on the fully-covered subset. Env knobs:
    /// `CORPUS_FORMAT` (default PI), `CORPUS_REFEREE` (random|vmc|pimc, default
    /// vmc), `CORPUS_DUELS` (paired duels/pair, default 5), `CORPUS_BASE_SEED`
    /// (root seed, default 0 — vary it to get an INDEPENDENT re-measurement of the
    /// same decks under the same referee, i.e. the regression-to-the-mean control
    /// null for a referee arm), `CORPUS_MANIFEST` (when set, the gauntlet is
    /// the manifest's field, as in the shard runners; when not, every playable
    /// deck). A value that cannot be read stops the run. Run:
    /// `KAGGLE_DECKS=/path CORPUS_FORMAT=PI cargo test -p arcana-ai --release corpus_gauntlet -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn corpus_gauntlet() {
        use crate::deckeval_runner::{run_gauntlet, ExperimentConfig, Referee, RefereeBudgets};
        let base = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let format = std::env::var("CORPUS_FORMAT").unwrap_or_else(|_| "PI".into());
        let referee = Referee::from_env();
        let duels: u32 = crate::settings::or("CORPUS_DUELS", 5);
        let base_seed: u64 = crate::settings::or("CORPUS_BASE_SEED", 0);

        let reg = arcana_cards::build_catalog();
        let dir = std::path::Path::new(&base).join(&format);
        let loaded = decks_from_dir(&dir, &format, &reg).expect("read corpus dir");
        let report = coverage_report(&loaded, 60, 60);
        println!("\n{}", report.format_table());

        let playable = playable_decks(&loaded, 60, 60);
        println!("\nplayable {format} decks: {}", playable.len());
        // As the shard runners: with `CORPUS_MANIFEST` set, the manifest's
        // field in the manifest's order, and not every playable deck in
        // directory order. Seeds derive from deck indices, so the two are
        // different experiments.
        let decks = require_manifest(playable);
        println!("in the gauntlet: {} ({})", decks.len(),
            if crate::settings::var("CORPUS_MANIFEST").is_some() { "the field of CORPUS_MANIFEST" }
            else { "every playable deck; CORPUS_MANIFEST is not set" });
        if decks.len() < 2 {
            println!("not enough playable decks to run a gauntlet");
            return;
        }
        let cfg = ExperimentConfig {
            referee,
            paired_duels_per_pair: duels,
            max_steps: 4000,
            base_seed,
            bootstrap_samples: 2000,
            budgets: RefereeBudgets::from_env(),
        };
        let gauntlet = run_gauntlet(&decks, &reg, &cfg);
        println!("\n{}\n", gauntlet.format_table());
        println!("{}", gauntlet.to_csv());
    }

    /// One shard of [`corpus_gauntlet`] for a cluster array: the duels of the
    /// pairs whose index in [`crate::deckeval_runner::gauntlet_pairs`] is `k`
    /// modulo `K` (`CORPUS_SHARD=k/K`, default `0/1`, the whole gauntlet), each
    /// played by [`crate::deckeval_runner::play_duel`] exactly as
    /// `run_gauntlet` plays it. No aggregation: it prints the playable decks
    /// and one row per duel, which merge across shards.
    ///
    ///   `config,<referee>,<budgets>,<duels>,<base seed>,<k>/<K>`
    ///   `deck,<index>,<name>`
    ///   `duel,<i>,<j>,<d>,<a_i>,<a_j>,<b_i>,<b_j>,<seconds>`
    ///
    /// where game A seats deck i first and game B swaps seats. Same variables
    /// as `corpus_gauntlet`: `CORPUS_POLICIES=capsule` gives A2.1's capsule
    /// policies instead of the field's ([`crate::deckeval_runner::RefereeBudgets`]),
    /// and `CORPUS_PIMC_SAMPLES`/`CORPUS_PIMC_CAP` set PIMC's budget;
    /// `CORPUS_DUELS` defaults to 1 here.
    /// `KAGGLE_DECKS=<dir> CORPUS_SHARD=0/8 cargo test -p arcana-ai --release corpus_gauntlet_shard -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn corpus_gauntlet_shard() {
        use crate::deckeval_runner::{gauntlet_pairs, play_duel, ExperimentConfig, Referee, RefereeBudgets};
        use std::time::Instant;
        let base = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let format = std::env::var("CORPUS_FORMAT").unwrap_or_else(|_| "PI".into());
        let referee = Referee::from_env();
        let env = |k: &str, default: u64| -> u64 {
            crate::settings::or(k, default)
        };
        let duels = env("CORPUS_DUELS", 1) as u32;
        let (k, shards) = std::env::var("CORPUS_SHARD")
            .ok()
            .map(|s| {
                let (a, b) = s.split_once('/').expect("CORPUS_SHARD is k/K");
                (a.parse::<usize>().expect("k"), b.parse::<usize>().expect("K"))
            })
            .unwrap_or((0, 1));
        assert!(k < shards, "CORPUS_SHARD {k}/{shards}: k must be below K");

        let reg = arcana_cards::build_catalog();
        let dir = std::path::Path::new(&base).join(&format);
        let loaded = decks_from_dir(&dir, &format, &reg).expect("read corpus dir");
        let decks = require_manifest(playable_decks(&loaded, 60, 60));
        for (i, d) in decks.iter().enumerate() {
            println!("deck,{i},{}", d.name);
        }
        let cfg = ExperimentConfig {
            referee,
            paired_duels_per_pair: duels,
            max_steps: 4000,
            base_seed: env("CORPUS_BASE_SEED", 0),
            bootstrap_samples: 0,
            budgets: RefereeBudgets::from_env(),
        };
        println!(
            "config,{:?},{:?},{duels},{},{k}/{shards}",
            cfg.referee, cfg.budgets, cfg.base_seed
        );
        for (p, &(i, j)) in gauntlet_pairs(decks.len()).iter().enumerate() {
            if p % shards != k {
                continue;
            }
            for d in 0..duels {
                let t = Instant::now();
                let r = play_duel(&decks, &reg, &cfg, i, j, d);
                println!(
                    "duel,{i},{j},{d},{},{},{},{},{:.2}",
                    r.a_i, r.a_j, r.b_i, r.b_j, t.elapsed().as_secs_f64()
                );
            }
        }
    }

    /// A1.5ci's head-to-heads as shards for a cluster array: one policy on
    /// both seats, differing only in the pool its search takes its candidates
    /// from ([`crate::search::TopRule`]: `plays`, the shipped repair; `every`,
    /// the selection before it; `filter`, handoff 14's probe filter). The five
    /// seed decks of A2.1 (playable indices 6, 9, 19, 41 and 43) against each
    /// other, both seat orders, and each arm on each side of the same shuffle:
    /// 40 games a seed, the design and seeds of handoff 14's probe
    /// (`h2h` mode), so `TOP_ARMS=every,every TOP_FLIPS=0` replays its
    /// `verify-mf-*` games, the shipped policies at `e276894a`, by trace.
    /// The games are numbered in that order and shard `k/K` plays those whose
    /// number is `k` modulo `K`. It prints, each on a line of its own:
    ///
    ///   `config,top,<policy>,<budget>,<arm A>,<arm B>,<first seed>,<seeds>,<flips>,<k>/<K>`
    ///   `deck,<index>,<name>`
    ///   `game,<seed>,<i>,<j>,<ab>,<flip>,<s0>,<s1>,<arm0>,<arm1>,<ending>,<actions>,<turns>,
    ///    <casts0>,<casts1>,<opp_turn_casts0>,<opp_turn_casts1>,<taps0>,<taps1>,
    ///    <taps_upkeep0>,<taps_upkeep1>,<taps_off_main0>,<taps_off_main1>,
    ///    <lost_ends0>,<lost_ends1>,<lost_units0>,<lost_units1>,<scored>,<trace>,<seconds>`
    ///
    /// Seat 0 plays deck `s0` under `arm0`. `ending` is `win0`, `win1`,
    /// `draw`, or a bound: `action_cap` (20,000 actions), `board_cap` (200
    /// permanents) or `wall_cap` (`TOP_GAME_SECONDS`, default 1,800). A cast
    /// on the opponent's turn is one made while the other seat is active; a
    /// mana ability off main is one activated outside a main phase of the
    /// seat's own turn and outside a choice that asks for mana; mana is lost
    /// at a step end when an action ends the step and the seat's pool holds
    /// fewer units after it. `trace` hashes every action as the probe did.
    ///
    /// `TOP_POLICY` `pimc` (default) or `vmc`; `TOP_BUDGET` samples or
    /// rollouts, step cap, candidates (default 16,160,10 for PIMC, 10,30,16
    /// for `vmc-material`); `TOP_ARMS` (default `plays,every`); `TOP_SEEDS`
    /// first,count (default 20261111,1); `TOP_FLIPS` (default `0,1`).
    /// `KAGGLE_DECKS=<dir> CORPUS_SHARD=0/40 TOP_POLICY=pimc cargo test -p arcana-ai --release top_of_search_shard -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn top_of_search_shard() {
        use crate::search::{MaterialValue, PimcPolicy, StatePolicy, TopRule, ValueMcPolicy};
        use arcana_core::actions::Action;
        use arcana_core::engine::{new_game, step, EngineYield};
        use arcana_core::legal_actions::{is_mana_activation, pending_choice_asks_mana};
        use std::hash::{Hash, Hasher};
        use std::time::Instant;
        const SEED_DECKS: [usize; 5] = [6, 9, 19, 41, 43];
        // Handoff 14's seed mix, verbatim.
        fn mix4(a: u64, b: u64, c: u64, d: u64) -> u64 {
            let mut x = a.wrapping_add(0x9E37_79B9_7F4A_7C15);
            for v in [b, c, d] {
                x ^= v.wrapping_add(0x9E37_79B9_7F4A_7C15);
                x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                x ^= x >> 27;
            }
            x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^= x >> 31;
            x
        }
        let arm = |s: &str| match s {
            "plays" => TopRule::Plays,
            "every" => TopRule::Every,
            "filter" => TopRule::Filter,
            _ => panic!("an arm is plays, every or filter: {s}"),
        };
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        let pimc = match var("TOP_POLICY", "pimc").as_str() {
            "pimc" => true,
            "vmc" => false,
            p => panic!("TOP_POLICY is pimc or vmc: {p}"),
        };
        let budget: Vec<u64> = var("TOP_BUDGET", if pimc { "16,160,10" } else { "10,30,16" })
            .split(',').map(|x| x.parse().expect("TOP_BUDGET is three numbers")).collect();
        assert_eq!(budget.len(), 3, "TOP_BUDGET is samples or rollouts, step cap, candidates");
        let arms_text = var("TOP_ARMS", "plays,every");
        let (a, b) = arms_text.split_once(',').expect("TOP_ARMS is two arms");
        let (arm_a, arm_b) = (arm(a), arm(b));
        let seeds: Vec<u64> = var("TOP_SEEDS", "20261111,1")
            .split(',').map(|x| x.parse().expect("TOP_SEEDS is first,count")).collect();
        let flips: Vec<u8> = var("TOP_FLIPS", "0,1")
            .split(',').map(|x| x.parse().expect("TOP_FLIPS lists 0 and/or 1")).collect();
        let wall: f64 = var("TOP_GAME_SECONDS", "1800").parse().expect("TOP_GAME_SECONDS");
        let (k, shards) = std::env::var("CORPUS_SHARD")
            .ok()
            .map(|s| {
                let (a, b) = s.split_once('/').expect("CORPUS_SHARD is k/K");
                (a.parse::<usize>().expect("k"), b.parse::<usize>().expect("K"))
            })
            .unwrap_or((0, 1));
        assert!(k < shards, "CORPUS_SHARD {k}/{shards}: k must be below K");

        let base = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let reg = arcana_cards::build_catalog();
        let loaded = decks_from_dir(std::path::Path::new(&base).join("PI"), "PI", &reg)
            .expect("read corpus dir");
        let decks = require_manifest(playable_decks(&loaded, 60, 60));
        // A line of its own first: a single-threaded libtest prints the
        // test's name before its output, on the same line.
        println!();
        println!("config,top,{},{},{a},{b},{},{},{},{k}/{shards}",
            if pimc { "pimc" } else { "vmc" },
            budget.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("/"),
            seeds[0], seeds[1],
            flips.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("/"));
        for &d in &SEED_DECKS {
            println!("deck,{d},{}", decks[d].name);
        }
        let mut jobs = Vec::new();
        for seed in seeds[0]..seeds[0] + seeds[1] {
            for (x, &i) in SEED_DECKS.iter().enumerate() {
                for &j in &SEED_DECKS[x + 1..] {
                    for ab in ["A", "B"] {
                        for &flip in &flips {
                            jobs.push((seed, i, j, ab, flip));
                        }
                    }
                }
            }
        }
        let name = |t: TopRule| match t {
            TopRule::Plays => "plays",
            TopRule::Every => "every",
            TopRule::Filter => "filter",
        };
        for (n, &(seed, i, j, ab, flip)) in jobs.iter().enumerate() {
            if n % shards != k { continue; }
            let t0 = Instant::now();
            let engine_seed = mix4(seed, i as u64, j as u64, 0);
            let (s0, s1, policy_seed) =
                if ab == "A" { (i, j, engine_seed ^ 0xF00D) } else { (j, i, engine_seed ^ 0xBEEF) };
            let seats = vec![decks[s0].cards.clone(), decks[s1].cards.clone()];
            let tops = if flip == 0 { [arm_a, arm_b] } else { [arm_b, arm_a] };
            let bot = |seat: usize| -> Box<dyn StatePolicy> {
                let seed = policy_seed ^ if seat == 0 { 0xA } else { 0xB };
                if pimc {
                    let mut p = PimcPolicy::with_budget(seed, seats.clone(), budget[0] as u32,
                        budget[1] as u32, budget[2] as usize);
                    p.top = tops[seat];
                    Box::new(p)
                } else {
                    let mut p = ValueMcPolicy::with_budget(Box::new(MaterialValue), seed,
                        budget[0] as u32, budget[1] as u32, budget[2] as usize);
                    p.top = tops[seat];
                    Box::new(p)
                }
            };
            let mut bots = [bot(0), bot(1)];
            let (mut state, mut yld) = new_game(seats.clone(), &reg, engine_seed);
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            let (mut actions, mut scored) = (0u32, 0u32);
            let mut casts = [0u32; 2];
            let mut opp_casts = [0u32; 2];
            let mut taps = [0u32; 2];
            let mut taps_upkeep = [0u32; 2];
            let mut taps_off = [0u32; 2];
            let mut lost_ends = [0u32; 2];
            let mut lost_units = [0u32; 2];
            let ending = loop {
                let (player, legal) = match &yld {
                    EngineYield::GameOver(r) => break match r {
                        arcana_core::state::GameResult::Win(0) => "win0",
                        arcana_core::state::GameResult::Win(_) => "win1",
                        _ => "draw",
                    },
                    EngineYield::PendingDecision { player, legal_actions, .. } =>
                        (*player, legal_actions.clone()),
                };
                if actions >= 20_000 { break "action_cap"; }
                if t0.elapsed().as_secs_f64() > wall { break "wall_cap"; }
                if legal.len() > 1 { scored += 1; }
                let action = bots[player as usize].choose(&state, &reg, player, &legal);
                format!("{action:?}").hash(&mut hasher);
                let p = player as usize;
                match &action {
                    Action::CastSpell { .. } => {
                        casts[p] += 1;
                        if state.turn.active_player != player { opp_casts[p] += 1; }
                    }
                    a @ Action::ActivateAbility { .. } if is_mana_activation(&state, a, &reg) => {
                        taps[p] += 1;
                        if state.turn.step == arcana_core::turn::Step::Upkeep { taps_upkeep[p] += 1; }
                        if !pending_choice_asks_mana(&state, &reg)
                            && !(state.turn.active_player == player && state.turn.phase.is_main())
                        {
                            taps_off[p] += 1;
                        }
                    }
                    _ => {}
                }
                let at = (state.turn.turn_number, state.turn.phase, state.turn.step);
                let before: Vec<usize> = (0..2u8).map(|q| state.player(q).mana_pool.iter().count()).collect();
                let (s, y) = step(state, action, &reg);
                state = s; yld = y; actions += 1;
                if (state.turn.turn_number, state.turn.phase, state.turn.step) != at {
                    for q in 0..2usize {
                        let after = state.player(q as u8).mana_pool.iter().count();
                        if after < before[q] {
                            lost_ends[q] += 1;
                            lost_units[q] += (before[q] - after) as u32;
                        }
                    }
                }
                let size = state.objects.objects_in_zone(arcana_core::zones::Zone::Battlefield).count();
                if size > 200 { break "board_cap"; }
            };
            println!(
                "game,{seed},{i},{j},{ab},{flip},{s0},{s1},{},{},{ending},{actions},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{scored},{:016x},{:.2}",
                name(tops[0]), name(tops[1]), state.turn.turn_number,
                casts[0], casts[1], opp_casts[0], opp_casts[1], taps[0], taps[1],
                taps_upkeep[0], taps_upkeep[1], taps_off[0], taps_off[1],
                lost_ends[0], lost_ends[1], lost_units[0], lost_units[1],
                hasher.finish(), t0.elapsed().as_secs_f64());
        }
    }

    /// A1.5gu's head-to-heads as shards, in [`top_of_search_shard`]'s design:
    /// one sampled policy on both seats, differing only in what its worlds
    /// hold under the cards the decider's own pending choice is showing them
    /// ([`crate::search::ShownRule`]: `seen`, the repair, the cards that are
    /// there; `hidden`, the projection before it, other cards of the deck).
    /// The five seed decks against each other, both seat orders, each arm on
    /// each side of the same shuffle: 40 games a seed. It prints, each on a
    /// line of its own:
    ///
    ///   `config,shown,<policy>,<budget>,<arm A>,<arm B>,<first seed>,<seeds>,<flips>,<k>/<K>,<decks>`
    ///   `deck,<index>,<name>`
    ///   `game,<seed>,<i>,<j>,<ab>,<flip>,<s0>,<s1>,<arm0>,<arm1>,<ending>,<actions>,<turns>,
    ///    <casts0>,<casts1>,<order0>,<order1>,<dig0>,<dig1>,<search0>,<search1>,
    ///    <other0>,<other1>,<asked0>,<asked1>,<differ0>,<differ1>,<reseed0>,<reseed1>,
    ///    <scored>,<trace>,<seconds>`
    ///
    /// `order`, `dig`, `search` and `other` count a seat's decisions at which
    /// its pending choice shows it a card its view would otherwise hide: an
    /// ordering (scry, surveil), a pick from the top of a library, a search
    /// of one, any other choice (a pick from a revealed hand, an explore). `asked` counts those with more than one legal
    /// answer. At each of them two fresh policies of the game's budget, one
    /// per arm and seeded alike, are asked beside the seat's own; `differ`
    /// counts those where their answers differ. A third, the `seen` arm
    /// under another seed, is asked too, and `reseed` counts those where it
    /// answers differently from the first `seen`: how often the search's own
    /// sampling moves the answer, which `differ` is read against.
    ///
    /// `SHOWN_POLICY` `vmc` (default: sampled-state `ValueMcPolicy` on the
    /// material leaf, the web bot's search), `pimc` or `ismcts`;
    /// `SHOWN_BUDGET` rollouts, samples or iterations, then step cap, then
    /// candidates (default 6,25,10 for `vmc`, the web's Normal; 16,160,10
    /// for PIMC; 80,200,16 for ISMCTS, its own default); `SHOWN_ARMS` (default
    /// `seen,hidden`); `SHOWN_SEEDS` first,count (default 20261223,1);
    /// `SHOWN_FLIPS` (default `0,1`); `SHOWN_DECKS`, playable indices whose
    /// every pair is played (default the five seed decks), or `field`, each
    /// deck of the field against the next: four games a deck a seed.
    /// `CORPUS_MANIFEST`, as for the other field shards, pins the field to
    /// the manifest's decks; without it every playable deck is the field.
    /// `KAGGLE_DECKS=<dir> CORPUS_MANIFEST=$PWD/docs/a2-field/manifest-PI.csv CORPUS_SHARD=0/40 cargo test -p arcana-ai --release shown_by_choice_shard -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn shown_by_choice_shard() {
        use crate::information_set::project_hiding_what_a_choice_shows;
        use crate::search::{IsmctsPolicy, MaterialValue, PimcPolicy, ShownRule, StatePolicy, ValueMcPolicy};
        use arcana_core::actions::{Action, ChoiceFollowUp, ChoiceKind};
        use arcana_core::engine::{new_game, step, EngineYield};
        use arcana_core::view::shown_by_pending_choice;
        use std::hash::{Hash, Hasher};
        use std::time::Instant;
        // `top_of_search_shard`'s seed mix, verbatim.
        fn mix4(a: u64, b: u64, c: u64, d: u64) -> u64 {
            let mut x = a.wrapping_add(0x9E37_79B9_7F4A_7C15);
            for v in [b, c, d] {
                x ^= v.wrapping_add(0x9E37_79B9_7F4A_7C15);
                x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                x ^= x >> 27;
            }
            x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^= x >> 31;
            x
        }
        let arm = |s: &str| match s {
            "seen" => ShownRule::Seen,
            "hidden" => ShownRule::Hidden,
            _ => panic!("an arm is seen or hidden: {s}"),
        };
        let name = |t: ShownRule| match t {
            ShownRule::Seen => "seen",
            ShownRule::Hidden => "hidden",
        };
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        let policy = var("SHOWN_POLICY", "vmc");
        let default_budget = match policy.as_str() {
            "vmc" => "6,25,10",
            "pimc" => "16,160,10",
            "ismcts" => "80,200,16",
            p => panic!("SHOWN_POLICY is vmc, pimc or ismcts: {p}"),
        };
        let budget: Vec<u64> = var("SHOWN_BUDGET", default_budget)
            .split(',').map(|x| x.parse().expect("SHOWN_BUDGET is three numbers")).collect();
        assert_eq!(budget.len(), 3, "SHOWN_BUDGET is rollouts or samples, step cap, candidates");
        let arms_text = var("SHOWN_ARMS", "seen,hidden");
        let (a, b) = arms_text.split_once(',').expect("SHOWN_ARMS is two arms");
        let (arm_a, arm_b) = (arm(a), arm(b));
        let seeds: Vec<u64> = var("SHOWN_SEEDS", "20261223,1")
            .split(',').map(|x| x.parse().expect("SHOWN_SEEDS is first,count")).collect();
        assert_eq!(seeds.len(), 2, "SHOWN_SEEDS is first,count");
        let flips: Vec<u8> = var("SHOWN_FLIPS", "0,1")
            .split(',').map(|x| x.parse().expect("SHOWN_FLIPS lists 0 and/or 1")).collect();
        let wall: f64 = var("SHOWN_GAME_SECONDS", "1800").parse().expect("SHOWN_GAME_SECONDS");
        let (k, shards) = std::env::var("CORPUS_SHARD")
            .ok()
            .map(|s| {
                let (a, b) = s.split_once('/').expect("CORPUS_SHARD is k/K");
                (a.parse::<usize>().expect("k"), b.parse::<usize>().expect("K"))
            })
            .unwrap_or((0, 1));
        assert!(k < shards, "CORPUS_SHARD {k}/{shards}: k must be below K");

        let base = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let reg = arcana_cards::build_catalog();
        let loaded = decks_from_dir(std::path::Path::new(&base).join("PI"), "PI", &reg)
            .expect("read corpus dir");
        let decks = require_manifest(playable_decks(&loaded, 60, 60));
        // The decks and their pairings: a list plays every pair of it; the
        // field plays each deck against the next, the last against the first.
        let deck_text = var("SHOWN_DECKS", "6,9,19,41,43");
        let (picked, pairs): (Vec<usize>, Vec<(usize, usize)>) = if deck_text == "field" {
            let n = decks.len();
            ((0..n).collect(), (0..n).map(|i| (i, (i + 1) % n)).collect())
        } else {
            let list: Vec<usize> = deck_text.split(',')
                .map(|x| x.parse().expect("SHOWN_DECKS is field or deck indices")).collect();
            assert!(list.iter().all(|&d| d < decks.len()), "SHOWN_DECKS names a deck past the field");
            let mut pairs = Vec::new();
            for (x, &i) in list.iter().enumerate() {
                for &j in &list[x + 1..] { pairs.push((i, j)); }
            }
            (list, pairs)
        };
        println!();
        println!("config,shown,{},{},{a},{b},{},{},{},{k}/{shards},{deck_text}",
            policy,
            budget.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("/"),
            seeds[0], seeds[1],
            flips.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("/"));
        for &d in &picked {
            println!("deck,{d},{}", decks[d].name);
        }
        let mut jobs = Vec::new();
        for seed in seeds[0]..seeds[0] + seeds[1] {
            for &(i, j) in &pairs {
                for ab in ["A", "B"] {
                    for &flip in &flips {
                        jobs.push((seed, i, j, ab, flip));
                    }
                }
            }
        }
        for (n, &(seed, i, j, ab, flip)) in jobs.iter().enumerate() {
            if n % shards != k { continue; }
            let t0 = Instant::now();
            let engine_seed = mix4(seed, i as u64, j as u64, 0);
            let (s0, s1, policy_seed) =
                if ab == "A" { (i, j, engine_seed ^ 0xF00D) } else { (j, i, engine_seed ^ 0xBEEF) };
            let seats = vec![decks[s0].cards.clone(), decks[s1].cards.clone()];
            let rules = if flip == 0 { [arm_a, arm_b] } else { [arm_b, arm_a] };
            let make = |seed: u64, rule: ShownRule| -> Box<dyn StatePolicy> {
                if policy == "pimc" {
                    let mut p = PimcPolicy::with_budget(seed, seats.clone(), budget[0] as u32,
                        budget[1] as u32, budget[2] as usize);
                    p.shown = rule;
                    Box::new(p)
                } else if policy == "ismcts" {
                    let mut p = IsmctsPolicy::with_budget(seed, seats.clone(), budget[0] as u32,
                        budget[1] as u32, budget[2] as usize);
                    p.shown = rule;
                    Box::new(p)
                } else {
                    let mut p = ValueMcPolicy::sampled_with_budget(Box::new(MaterialValue), seed,
                        budget[0] as u32, budget[1] as u32, budget[2] as usize, seats.clone());
                    p.shown = rule;
                    Box::new(p)
                }
            };
            let mut bots = [
                make(policy_seed ^ 0xA, rules[0]),
                make(policy_seed ^ 0xB, rules[1]),
            ];
            let (mut state, mut yld) = new_game(seats.clone(), &reg, engine_seed);
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            let (mut actions, mut scored) = (0u32, 0u32);
            let mut casts = [0u32; 2];
            // order, dig, search, other
            let mut kinds = [[0u32; 2]; 4];
            let mut asked = [0u32; 2];
            let mut differ = [0u32; 2];
            let mut reseed = [0u32; 2];
            let ending = loop {
                let (player, legal) = match &yld {
                    EngineYield::GameOver(r) => break match r {
                        arcana_core::state::GameResult::Win(0) => "win0",
                        arcana_core::state::GameResult::Win(_) => "win1",
                        _ => "draw",
                    },
                    EngineYield::PendingDecision { player, legal_actions, .. } =>
                        (*player, legal_actions.clone()),
                };
                if actions >= 20_000 { break "action_cap"; }
                if t0.elapsed().as_secs_f64() > wall { break "wall_cap"; }
                if legal.len() > 1 { scored += 1; }
                let p = player as usize;
                // Does the pending choice show this seat a card its view
                // would otherwise hide?
                let before = project_hiding_what_a_choice_shows(&state, player);
                let shows = shown_by_pending_choice(&state, player).iter()
                    .any(|id| before.is_anonymous(*id));
                if shows {
                    let kind = match state.pending_choice.as_ref().map(|pc| &pc.kind) {
                        Some(ChoiceKind::OrderCards { .. }) => 0,
                        Some(ChoiceKind::PickCards { candidates, .. }) => {
                            let library = candidates.first().and_then(|&id| state.objects.get(id))
                                .is_some_and(|o| matches!(o.zone, arcana_core::zones::Zone::Library(_)));
                            match state.pending_choice_follow_up {
                                Some(ChoiceFollowUp::DigTopFinish { .. }) => 1,
                                _ if library => 2,
                                _ => 3,
                            }
                        }
                        _ => 3,
                    };
                    kinds[kind][p] += 1;
                    if legal.len() > 1 {
                        asked[p] += 1;
                        let probe = mix4(engine_seed, actions as u64, player as u64, 0x5E3);
                        let seen = make(probe, ShownRule::Seen).choose(&state, &reg, player, &legal);
                        let hidden = make(probe, ShownRule::Hidden).choose(&state, &reg, player, &legal);
                        if seen != hidden { differ[p] += 1; }
                        let again = make(probe ^ 0x9E37_79B9, ShownRule::Seen)
                            .choose(&state, &reg, player, &legal);
                        if seen != again { reseed[p] += 1; }
                    }
                }
                let action = bots[p].choose(&state, &reg, player, &legal);
                format!("{action:?}").hash(&mut hasher);
                if matches!(action, Action::CastSpell { .. }) { casts[p] += 1; }
                let (s, y) = step(state, action, &reg);
                state = s; yld = y; actions += 1;
                let size = state.objects.objects_in_zone(arcana_core::zones::Zone::Battlefield).count();
                if size > 200 { break "board_cap"; }
            };
            println!(
                "game,{seed},{i},{j},{ab},{flip},{s0},{s1},{},{},{ending},{actions},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{scored},{:016x},{:.2}",
                name(rules[0]), name(rules[1]), state.turn.turn_number,
                casts[0], casts[1], kinds[0][0], kinds[0][1], kinds[1][0], kinds[1][1],
                kinds[2][0], kinds[2][1], kinds[3][0], kinds[3][1],
                asked[0], asked[1], differ[0], differ[1], reseed[0], reseed[1],
                hasher.finish(), t0.elapsed().as_secs_f64());
        }
    }

    /// The field is the manifest's decks in the manifest's order, whatever
    /// else is playable. A review found that one extra playable deck kept
    /// every digest and shifted indices; picking by name keeps every index,
    /// and a new card that makes more decks playable leaves the field as it
    /// was. A deck the manifest lists and the directory cannot play, or a
    /// malformed manifest, is refused before any game.
    #[test]
    fn the_field_is_the_manifests_decks_in_its_order() {
        let deck = |n: &str, c: u32| Deck { name: n.to_string(), cards: vec![c] };
        let names = |d: Vec<Deck>| d.iter().map(|d| (d.name.clone(), d.cards[0])).collect::<Vec<_>>();
        let manifest = "index,name,source,sha256\n0,A [1],1,x\n1,B [2],2,y\n";
        let want = vec![("A [1]".to_string(), 1), ("B [2]".to_string(), 2)];
        for (decks, why) in [
            (vec![deck("A [1]", 1), deck("B [2]", 2)], "the field alone"),
            (vec![deck("C [3]", 3), deck("A [1]", 1), deck("B [2]", 2)], "an extra deck first"),
            (vec![deck("A [1]", 1), deck("C [3]", 3), deck("B [2]", 2)], "an extra deck between"),
            (vec![deck("B [2]", 2), deck("A [1]", 1)], "another order"),
        ] {
            assert_eq!(field_decks(decks, manifest).map(names), Ok(want.clone()), "{why}");
        }
        for (decks, manifest, why) in [
            (vec![deck("A [1]", 1)], manifest, "a missing deck"),
            (vec![deck("A [1]", 1), deck("B [9]", 9)], manifest, "another deck"),
            (vec![deck("A [1]", 1), deck("B [2]", 2), deck("B [2]", 2)], manifest, "a deck playable twice"),
            (vec![deck("A [1]", 1)], "index,name\n0,A [1]\n", "a malformed manifest"),
            (vec![deck("A [1]", 1), deck("B [2]", 2)], "index,name,source,sha256\n0,A [1],1,x\n2,B [2],2,y\n",
                "an index out of line"),
            (vec![deck("A [1]", 1)], "index,name,source,sha256\n0,A [1],1,x\n1,A [1],1,x\n",
                "a name listed twice"),
        ] {
            assert!(field_decks(decks, manifest).is_err(), "{why} must be refused");
        }
    }

    /// A2.2's arm X as shards for a cluster array: [`crate::deckeval_runner::play_block`]
    /// for the pairs whose index in [`crate::deckeval_runner::gauntlet_pairs`]
    /// is `k` modulo `K` (`CORPUS_SHARD=k/K`, default `0/1`), `vmc-material`
    /// (pilot A) against PIMC (pilot B) at the budgets [`corpus_gauntlet_shard`]
    /// reads (`CORPUS_POLICIES=capsule`, `CORPUS_PIMC_SAMPLES`, `CORPUS_PIMC_CAP`).
    /// `CORPUS_BLOCKS` blocks a pair (default 1). It prints the playable decks
    /// and one row per block, which merge across shards:
    ///
    ///   `config,block,<budgets>,<blocks>,<base seed>,<k>/<K>`
    ///   `deck,<index>,<name>`
    ///   `block,<i>,<j>,<d>,<g1>,<g2>,<g3>,<g4>,<seconds>`
    ///
    /// where `g1` to `g4` are `vmc-material`'s points in the block's four games
    /// in `BLOCK_GAMES` order.
    /// `KAGGLE_DECKS=<dir> CORPUS_SHARD=0/8 CORPUS_POLICIES=capsule CORPUS_PIMC_SAMPLES=32 CORPUS_PIMC_CAP=320 cargo test -p arcana-ai --release corpus_block_shard -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn corpus_block_shard() {
        use crate::deckeval_runner::{gauntlet_pairs, play_block, ExperimentConfig, Referee, RefereeBudgets};
        use std::time::Instant;
        let base = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let format = std::env::var("CORPUS_FORMAT").unwrap_or_else(|_| "PI".into());
        let env = |k: &str, default: u64| -> u64 {
            crate::settings::or(k, default)
        };
        let blocks = env("CORPUS_BLOCKS", 1) as u32;
        let (k, shards) = std::env::var("CORPUS_SHARD")
            .ok()
            .map(|s| {
                let (a, b) = s.split_once('/').expect("CORPUS_SHARD is k/K");
                (a.parse::<usize>().expect("k"), b.parse::<usize>().expect("K"))
            })
            .unwrap_or((0, 1));
        assert!(k < shards, "CORPUS_SHARD {k}/{shards}: k must be below K");

        let reg = arcana_cards::build_catalog();
        let dir = std::path::Path::new(&base).join(&format);
        let loaded = decks_from_dir(&dir, &format, &reg).expect("read corpus dir");
        let decks = require_manifest(playable_decks(&loaded, 60, 60));
        for (i, d) in decks.iter().enumerate() {
            println!("deck,{i},{}", d.name);
        }
        let cfg = ExperimentConfig {
            referee: Referee::VmcMaterial,
            paired_duels_per_pair: blocks,
            max_steps: 4000,
            base_seed: env("CORPUS_BASE_SEED", 0),
            bootstrap_samples: 0,
            budgets: RefereeBudgets::from_env(),
        };
        println!("config,block,{:?},{blocks},{},{k}/{shards}", cfg.budgets, cfg.base_seed);
        for (p, &(i, j)) in gauntlet_pairs(decks.len()).iter().enumerate() {
            if p % shards != k {
                continue;
            }
            for d in 0..blocks {
                let t = Instant::now();
                let [g1, g2, g3, g4] = play_block(&decks, &reg, &cfg, i, j, d);
                println!("block,{i},{j},{d},{g1},{g2},{g3},{g4},{:.2}", t.elapsed().as_secs_f64());
            }
        }
    }

    /// Build FIDELITY-CONTROLLED Pioneer subsets to separate referee-bias from
    /// card-fidelity-bias: fully-covered maindecks with NO GAP-approximated cards
    /// (`strict`), plus a relaxed tier that allows only the low-impact shockland
    /// "pay 2 life or tapped" payment approximation. Coverage is authoritative
    /// (`parse_deck_text().unresolved.is_empty()`); the GAP list mirrors
    /// `docs/gauntlet-results/approximated-cards.txt` with `(shocklands)` expanded
    /// to the ten exact names. Copies passing decklists to
    /// `FIDELITY_OUT/{strict,relaxed}/PI` and prints a survival report (counts +
    /// archetype buckets) BEFORE any scoring.
    /// `KAGGLE_DECKS=<dir> FIDELITY_OUT=<dir> cargo test -p arcana-ai --release build_fidelity_subset -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn build_fidelity_subset() {
        use std::collections::{BTreeMap, HashSet};
        let base = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let out = std::env::var("FIDELITY_OUT").expect("set FIDELITY_OUT");
        let reg = arcana_cards::build_catalog();

        // The low-impact "pay 2 life or enters tapped" payment approximation.
        let shocklands: HashSet<&str> = [
            "Blood Crypt", "Breeding Pool", "Godless Shrine", "Hallowed Fountain",
            "Overgrown Tomb", "Sacred Foundry", "Steam Vents", "Stomping Ground",
            "Temple Garden", "Watery Grave",
        ].into_iter().collect();
        // Every GAP-approximated card (approximated-cards.txt), shocklands expanded.
        let mut gap: HashSet<String> = [
            // NB: keep in sync with docs/gauntlet-results/approximated-cards.txt.
            // Done (fidelity grind, removed): Empyrean Eagle, Supreme Phantom,
            // Hangarback Walker, Winding Constrictor, Smuggler's Copter, Fatal Push.
            "Tarmogoyf", "Steel Leaf Champion", "Soul-Scar Mage",
            "Torbran, Thane of Red Fell",
            "Heart of Kiran", "Aethersphere Harvester",
            "Dig Through Time", "Wild Slash", "Boros Charm", "Censor",
            "Syncopate", "Stubborn Denial", "Once Upon a Time",
            "Castle Garenbrig", "Raging Ravine", "Creeping Tar Pit",
            "Field of the Dead", "Blast Zone",
        ].into_iter().map(String::from).collect();
        for s in &shocklands { gap.insert(s.to_string()); }

        let dir = std::path::Path::new(&base).join("PI");
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false)).collect();
        files.sort();

        let strict_dir = std::path::Path::new(&out).join("strict").join("PI");
        let relaxed_dir = std::path::Path::new(&out).join("relaxed").join("PI");
        std::fs::create_dir_all(&strict_dir).unwrap();
        std::fs::create_dir_all(&relaxed_dir).unwrap();

        let (mut n_total, mut n_covered, mut n_strict, mut n_relaxed) = (0u32, 0u32, 0u32, 0u32);
        let mut strict_arch: BTreeMap<String, u32> = BTreeMap::new();
        let mut relaxed_arch: BTreeMap<String, u32> = BTreeMap::new();
        // How many COVERED decks each GAP card blocks (fidelity worklist by leverage).
        let mut gap_blocks: BTreeMap<String, u32> = BTreeMap::new();
        for p in &files {
            n_total += 1;
            let txt = std::fs::read_to_string(p).unwrap();
            let parsed = parse_deck_text(&txt, &reg);
            if !parsed.unresolved.is_empty() { continue; } // not fully covered
            n_covered += 1;
            let names: Vec<String> = parsed.main.iter()
                .filter_map(|(cid, _)| reg.get(*cid)
                    .and_then(|d| reg.interner().resolve(d.name)).map(String::from))
                .collect();
            for n in names.iter().collect::<HashSet<_>>() {
                if gap.contains(n) { *gap_blocks.entry(n.clone()).or_insert(0) += 1; }
            }
            let strict_ok = names.iter().all(|n| !gap.contains(n));
            let relaxed_ok = names.iter().all(|n| !gap.contains(n) || shocklands.contains(n.as_str()));
            let arch = if parsed.name.is_empty() { "?".into() } else { parsed.name.clone() };
            let fname = p.file_name().unwrap();
            if relaxed_ok {
                n_relaxed += 1;
                *relaxed_arch.entry(arch.clone()).or_insert(0) += 1;
                std::fs::copy(p, relaxed_dir.join(fname)).unwrap();
            }
            if strict_ok {
                n_strict += 1;
                *strict_arch.entry(arch.clone()).or_insert(0) += 1;
                std::fs::copy(p, strict_dir.join(fname)).unwrap();
            }
        }
        println!("PI fidelity survival: total={n_total} covered={n_covered} \
                  strict(zero-GAP)={n_strict} relaxed(+shocklands)={n_relaxed}");
        println!("\nstrict archetypes ({} distinct):", strict_arch.len());
        for (a, n) in &strict_arch { println!("  {n:>3}  {a}"); }
        println!("\nrelaxed archetypes ({} distinct):", relaxed_arch.len());
        for (a, n) in &relaxed_arch { println!("  {n:>3}  {a}"); }
        let mut blocks: Vec<(&String, &u32)> = gap_blocks.iter().collect();
        blocks.sort_by(|a, b| b.1.cmp(a.1));
        println!("\nGAP cards by # of covered decks blocked (of {n_covered}):");
        for (card, n) in blocks { println!("  {n:>3}  {card}"); }
    }

    /// Select a SOURCE-AUDITABLE spanning-N control subset from the fidelity-fixed
    /// relaxed field (`CONTROL_IN`, i.e. the `relaxed/PI` output of
    /// [`build_fidelity_subset`]), deterministically by source id, for the four
    /// referee-arm buckets — Gruul Aggro, UW Spirit Aggro, Golgari Scales, Sultai
    /// Control. Copies the picks to `CONTROL_OUT/PI` and prints a manifest mapping
    /// each chosen source file stem to its bucket + archetype.
    ///
    /// This closes the provenance gap the historical 8-deck subset had: the loader
    /// preserves the file stem as [`LoadedDeck::source_id`] and the gauntlet now
    /// appends `[source_id]` to the deck name (see `subset-provenance-PI.txt`), so
    /// a gauntlet run over `CONTROL_OUT` emits source-auditable CSV rows. Its
    /// intended use is the regression-to-the-mean CONTROL for a referee arm: run
    /// [`corpus_gauntlet`] over `CONTROL_OUT` under VMC at two `CORPUS_BASE_SEED`
    /// values to get the same-referee re-measurement null, then compare that null
    /// band to the VMC->PIMC bucket movement.
    ///
    /// Bucket substrings mirror the gauntlet side of `placement_vs_gauntlet.py`;
    /// the FIRST matching bucket in priority order wins (independent of fullness),
    /// so a deck never spills into a secondary bucket. Run AFTER
    /// `build_fidelity_subset`:
    /// `CONTROL_IN=<fidelity_out>/relaxed/PI CONTROL_OUT=<dir> cargo test -p arcana-ai --release build_control_subset -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn build_control_subset() {
        let in_dir = std::env::var("CONTROL_IN")
            .expect("set CONTROL_IN to the relaxed fidelity field (…/relaxed/PI)");
        let out = std::env::var("CONTROL_OUT").expect("set CONTROL_OUT");
        let per_bucket: usize = crate::settings::or("CONTROL_PER_BUCKET", 2);
        let reg = arcana_cards::build_catalog();

        // (bucket label, archetype-name substrings). First match by priority wins.
        let buckets: [(&str, &[&str]); 4] = [
            ("Gruul Aggro", &["gruul aggro", "rg aggro"]),
            ("UW Spirit Aggro", &["uw spirit aggro", "spirit", "spirits"]),
            (
                "Golgari Scales",
                &["golgari aggro", "gb hardened", "golgari scales", "hardened", "harden ", "scales", "snakes"],
            ),
            ("Sultai Control", &["sultai control"]),
        ];

        let mut files: Vec<_> = std::fs::read_dir(&in_dir)
            .expect("read CONTROL_IN")
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
            .collect();
        files.sort(); // deterministic by source-id file stem

        let out_dir = std::path::Path::new(&out).join("PI");
        std::fs::create_dir_all(&out_dir).unwrap();

        // (source_id, archetype) picks per bucket.
        let mut picked: Vec<Vec<(String, String)>> = vec![Vec::new(); buckets.len()];
        for p in &files {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("deck")
                .to_string();
            let txt = std::fs::read_to_string(p).unwrap();
            let loaded = load_deck(stem, "PI", &txt, &reg);
            // The relaxed field is already covered, but re-check so the control
            // set is self-validating and gauntlet-playable (60-card maindeck).
            if !loaded.is_playable(60, 60) {
                continue;
            }
            let arch = loaded.name.to_lowercase();
            // First matching bucket by priority, independent of fullness.
            let Some(bi) = buckets
                .iter()
                .position(|(_, subs)| subs.iter().any(|s| arch.contains(s)))
            else {
                continue;
            };
            if picked[bi].len() >= per_bucket {
                continue;
            }
            picked[bi].push((loaded.source_id.clone(), loaded.name.clone()));
            std::fs::copy(p, out_dir.join(p.file_name().unwrap())).unwrap();
        }

        println!("control subset manifest (CONTROL_OUT={out}, per_bucket={per_bucket}):");
        println!("  {:<16}  {:<16}  archetype", "bucket", "source_id");
        let mut total = 0;
        for (bi, (label, _)) in buckets.iter().enumerate() {
            for (sid, arch) in &picked[bi] {
                println!("  {label:<16}  {sid:<16}  {arch}");
                total += 1;
            }
            if picked[bi].len() < per_bucket {
                println!(
                    "  !! {label}: only {} of {per_bucket} found in CONTROL_IN",
                    picked[bi].len()
                );
            }
        }
        println!("total control decks: {total} (target {})", per_bucket * buckets.len());
    }

    /// D43's outcome-blind replay of one arm-X block: block `DIAG_BLOCK`
    /// (default 0) of pair `DIAG_PAIR` (an index into `gauntlet_pairs`), played
    /// by the frozen runner's own `play_block_with` with the pilots
    /// `play_block` builds, each wrapped so that every decision prints one row
    /// of counter deltas ([`arcana_core::diag`], zeros unless built with
    /// `--features diag`). The wrapper only delegates and observes; it draws
    /// nothing and changes nothing. Rows:
    ///
    ///   `config,xdiag,<budgets>,<base>,<pair>,<i>,<j>,<d>,<diag enabled>`
    ///   `decision,<game>,<seat>,<A|B>,<n>,<turn>,<bf>,<effects>,<legal>,<secs>,<action fp>,`
    ///     `<char calls in rollouts by scope ;>,<char calls outside by scope ;>,`
    ///     `<effects walked in rollouts by scope ;>,<effects walked outside by scope ;>,`
    ///     `<legal calls r0p0;r0p1;r1p0;r1p1>,<legal lengths, same order>,`
    ///     `<rollout steps>,<rollout bf sum>,<bf max>,<effects sum>,<effects max>`
    ///   `points,<g1>,<g2>,<g3>,<g4>` only at a base seed no A2 arm registers
    ///   `done,<secs>`
    ///
    /// Scopes are `Other;Triggers;Sba;Legal;Plays`. No row carries a result at
    /// a registered seed: the block's points are dropped there unread.
    #[test]
    #[ignore]
    fn x_block_diag() {
        use crate::deckeval_runner::{gauntlet_pairs, play_block_with, RefereeBudgets};
        use crate::information_set::DeckList;
        use crate::search::{MaterialValue, PimcPolicy, StatePolicy, ValueMcPolicy};
        use arcana_core::actions::Action;
        use arcana_core::diag::{snapshot, clear_maxima, Counts, SCOPES};
        use arcana_core::registry::CardRegistry;
        use arcana_core::state::GameState;
        use arcana_core::types::PlayerId;
        use arcana_core::zones::Zone;
        use std::cell::Cell;
        use std::rc::Rc;
        use std::hash::{Hash, Hasher};
        use std::time::Instant;

        let var = |k: &str| std::env::var(k).ok();
        let base: u64 = var("CORPUS_BASE_SEED").expect("set CORPUS_BASE_SEED").parse().expect("seed");
        let registered = crate::settings::is_registered_seed(base);
        let pair: usize = var("DIAG_PAIR").expect("set DIAG_PAIR").parse().expect("DIAG_PAIR");
        let d: u32 = var("DIAG_BLOCK").map(|s| s.parse().expect("DIAG_BLOCK")).unwrap_or(0);

        let reg = arcana_cards::build_catalog();
        let format = var("CORPUS_FORMAT").unwrap_or_else(|| "PI".into());
        let dir = std::path::Path::new(&var("KAGGLE_DECKS").expect("set KAGGLE_DECKS")).join(&format);
        let loaded = decks_from_dir(&dir, &format, &reg).expect("read corpus dir");
        let decks = require_manifest(playable_decks(&loaded, 60, 60));
        let (i, j) = gauntlet_pairs(decks.len())[pair];
        let b = RefereeBudgets::from_env();
        println!("config,xdiag,{b:?},{base},{pair},{i},{j},{d},{}", arcana_core::diag::enabled());

        // `play_block`'s two pilots, verbatim (deckeval_runner.rs, A2.2's arm X).
        let vmc = move |s: u64, _seat_decks: Vec<DeckList>| -> Box<dyn StatePolicy> {
            Box::new(ValueMcPolicy::with_budget(
                Box::new(MaterialValue), s, b.vmc_rollouts, b.vmc_depth, b.vmc_candidates))
        };
        let pimc = move |s: u64, seat_decks: Vec<DeckList>| -> Box<dyn StatePolicy> {
            Box::new(PimcPolicy::with_budget(s, seat_decks, b.pimc_samples, b.pimc_cap, b.pimc_candidates))
        };

        struct Observed {
            inner: Box<dyn StatePolicy>,
            pilot: char,
            game: u32,
            n: Rc<Cell<u64>>,
        }
        fn join(v: &[u64]) -> String {
            v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(";")
        }
        impl StatePolicy for Observed {
            fn choose(&mut self, state: &GameState, registry: &CardRegistry,
                      decider: PlayerId, legal: &[Action]) -> Action {
                let before: Counts = snapshot();
                clear_maxima();
                let t = Instant::now();
                let a = self.inner.choose(state, registry, decider, legal);
                let secs = t.elapsed().as_secs_f64();
                let c = snapshot().since(&before);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                format!("{a:?}").hash(&mut h);
                let n = self.n.get();
                self.n.set(n + 1);
                let bf = state.objects.objects_in_zone(Zone::Battlefield).count();
                let flat = |m: [[u64; 2]; 2]| [m[0][0], m[0][1], m[1][0], m[1][1]];
                debug_assert_eq!(c.char_calls[0].len(), SCOPES);
                println!(
                    "decision,{},{decider},{},{n},{},{bf},{},{},{secs:.3},{:016x},{},{},{},{},{},{},{},{},{},{},{}",
                    self.game, self.pilot, state.turn.turn_number,
                    state.continuous_effects.len(), legal.len(), h.finish(),
                    join(&c.char_calls[1]), join(&c.char_calls[0]),
                    join(&c.char_effects[1]), join(&c.char_effects[0]),
                    join(&flat(c.legal_calls)), join(&flat(c.legal_len)),
                    c.rollout_steps, c.rollout_bf_sum, c.rollout_bf_max,
                    c.rollout_e_sum, c.rollout_e_max);
                a
            }
        }

        // `play_block_with` builds pilot A then pilot B for each game in
        // `BLOCK_GAMES` order (seat 0 first; A is seat 0 in games 1 and 3), so
        // counting each pilot's builds names the game.
        let (built_a, built_b, n) = (Cell::new(0u32), Cell::new(0u32), Rc::new(Cell::new(0u64)));
        let pilot_a = |s: u64, sd: Vec<DeckList>| -> Box<dyn StatePolicy> {
            let game = built_a.get();
            built_a.set(game + 1);
            Box::new(Observed { inner: vmc(s, sd), pilot: 'A', game, n: Rc::clone(&n) })
        };
        let pilot_b = |s: u64, sd: Vec<DeckList>| -> Box<dyn StatePolicy> {
            let game = built_b.get();
            built_b.set(game + 1);
            Box::new(Observed { inner: pimc(s, sd), pilot: 'B', game, n: Rc::clone(&n) })
        };
        let t = Instant::now();
        let points = play_block_with(&decks, &reg, base, 4000, i, j, d, &pilot_a, &pilot_b);
        if !registered {
            let [g1, g2, g3, g4] = points;
            println!("points,{g1},{g2},{g3},{g4}");
        }
        println!("done,{:.2}", t.elapsed().as_secs_f64());
    }
}
