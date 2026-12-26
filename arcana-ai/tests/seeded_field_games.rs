// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Whole games on fixed seeds, to show that a change plays the same ones
//! (the fingerprints) and to count the work the engine does in them. It
//! plays and measures; it asserts nothing about cost.
//!
//!     KAGGLE_DECKS=<decks> CORPUS_MANIFEST=docs/a2-field/manifest-PI.csv \
//!     SCAN_PAIR=6:9 SCAN_GAMES=4 SCAN_BASE=34000 SCAN_POLICY=vmc \
//!     cargo test --release -p arcana-ai --test seeded_field_games -- --ignored --nocapture
//!
//! `SCAN_PAIR` is two indices into the manifest's field. Game `k` has the
//! seed `SCAN_BASE + k`; even games seat the pair as written, odd games
//! swap it. `SCAN_POLICY` is the pilot of both seats: `vmc` (the true
//! state, 6 rollouts of 25 steps on 10 candidates) or `sampled` (the web's
//! normal bot, the same budget from sampled worlds). `SCAN_GAMES=0` does the
//! setup alone, so the difference of two runs under `perf stat` is the
//! games without the catalog. Rows:
//!
//!   `game,<policy>,<pair>,<seed>,<actions>,<fingerprint of the actions>`
//!
//! and, built with `--features diag`, the counts of [`arcana_core::diag`]
//! over all the games:
//!
//!   `work,<name>,<count>`

use arcana_ai::deck_corpus::{decks_from_dir, field_decks, playable_decks};
use arcana_ai::search::{play_match_recorded, MaterialValue, StatePolicy, ValueMcPolicy};
use arcana_ai::settings;
use arcana_core::diag;

#[test]
#[ignore = "a measurement: set KAGGLE_DECKS, CORPUS_MANIFEST and SCAN_PAIR"]
fn field_games_on_fixed_seeds() {
    let dir = std::path::PathBuf::from(settings::required::<String>("KAGGLE_DECKS")).join("PI");
    let manifest = settings::required::<String>("CORPUS_MANIFEST");
    let pair = settings::required::<String>("SCAN_PAIR");
    let games: u64 = settings::or("SCAN_GAMES", 1);
    let base: u64 = settings::or("SCAN_BASE", 34000);
    let sampled = settings::choice("SCAN_POLICY", &[("vmc", false), ("sampled", true)], false);
    assert!(!settings::is_registered_seed(base), "a measurement must not play at a registered seed");

    let reg = arcana_cards::build_catalog();
    let loaded = decks_from_dir(&dir, "PI", &reg).expect("read the decks");
    let text = std::fs::read_to_string(&manifest).expect("read CORPUS_MANIFEST");
    let decks = field_decks(playable_decks(&loaded, 60, 60), &text).expect("the manifest's field");
    let (i, j) = pair.split_once(':').expect("SCAN_PAIR is <i>:<j>");
    let (i, j): (usize, usize) = (i.parse().expect("SCAN_PAIR"), j.parse().expect("SCAN_PAIR"));
    let policy = if sampled { "sampled" } else { "vmc" };
    println!("config,{policy},{pair},{} v {},{base},{games}", decks[i].name, decks[j].name);

    for k in 0..games {
        let seed = base + k;
        let (a, b) = if k % 2 == 0 { (i, j) } else { (j, i) };
        let seats = vec![decks[a].cards.clone(), decks[b].cards.clone()];
        let pilot = |s: u64| -> Box<dyn StatePolicy> {
            let value = Box::new(MaterialValue);
            Box::new(if sampled {
                ValueMcPolicy::sampled_with_budget(value, s, 6, 25, 10, seats.clone())
            } else {
                ValueMcPolicy::with_budget(value, s, 6, 25, 10)
            })
        };
        let (mut p0, mut p1) = (pilot(seed ^ 0xA5A5), pilot(seed ^ 0x5A5A));
        let mut slots: Vec<&mut dyn StatePolicy> = vec![p0.as_mut(), p1.as_mut()];
        let (_, record) = play_match_recorded(seats.clone(), &reg, seed, &mut slots, 4000);
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for byte in format!("{:?}", record.actions).bytes() {
            h = (h ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        println!("game,{policy},{pair},{seed},{},{h:016x}", record.actions.len());
    }
    if diag::enabled() { print_counts(); }
}

fn print_counts() {
    let w = diag::work();
    let c = diag::snapshot();
    let e = arcana_core::exact::counts();
    let s = arcana_core::char_cache::stats();
    let sum = |m: [[u64; diag::SCOPES]; 2]| m.iter().flatten().sum::<u64>();
    for (name, n) in [
        ("steps", w.steps), ("rollout steps", c.rollout_steps),
        ("objects before a step", w.step_objects), ("effects before a step", w.step_effects),
        ("battlefield after a rollout step", c.rollout_bf_sum),
        ("characteristics_view queries", w.queries), ("effect-list length at a query", w.query_effects),
        ("printed-is-final scans", w.scans), ("effects those scans visited", w.scanned),
        ("answered as printed", e.printed_views), ("answered by the memo", e.memo_hits),
        ("answered by the cache", s.hits), ("cache misses", s.misses), ("cache bypassed", s.bypassed),
        ("pipelines run", sum(c.char_calls)), ("effect-list length at a pipeline", sum(c.char_effects)),
        ("legal_actions calls", c.legal_calls.iter().flatten().sum()),
        ("trigger sources visited", e.source_visits),
        ("plans applied", w.plans), ("actions of plans applied", w.plan_steps),
        ("zone index reads", w.index_reads), ("ids those reads returned", w.index_ids),
    ] {
        println!("work,{name},{n}");
    }
}
