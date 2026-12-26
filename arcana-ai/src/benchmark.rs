// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Controlled RL benchmark — the internally-valid successor to the
//! deckbuilding-as-evaluation arc.
//!
//! # Why this exists
//!
//! The deckbuild-eval arc tried to make deck-strength rankings track the *real
//! MTGTop8 metagame*; a skeptical review + a same-referee control
//! (`docs/gauntlet-results/control-arm-PI.txt`) showed that axis is blocked by a
//! top-8-**censored** target, N=4 buckets, and a narrow field — none cheap to
//! fix. This module drops "match reality" and measures something we *can* fully
//! control: **how strong is a policy on a fixed, source-auditable deck capsule**,
//! and **can we distill an expensive search (PIMC) into a cheap value leaf**.
//!
//! # The benchmark
//!
//! - **Domain:** the fixed Pioneer capsule (`docs/capsule-pioneer/seeds/`), five
//!   real archetype decks whose file stems are Kaggle source ids (auditable).
//! - **Metric:** policy strength = point-rate (win = 1, draw = ½) in a
//!   **mirror** round-robin — for each capsule deck, every contestant plays that
//!   same deck, so the only thing that varies is the *policy*. Averaging across
//!   the five archetypes gives a deck-robust policy score.
//! - **Held-out opponent discipline:** a learned leaf is trained on self-play
//!   data from a *teacher* policy; its strength is read primarily **vs a
//!   different, stronger opponent** (PIMC) it was not trained against, so we
//!   don't score a policy on the very distribution it was fit to (the Goodhart
//!   trap the capsule A/B already exposed). [`PolicyScore::held_out_vs`] carries
//!   which opponent is a given leaf's teacher.
//!
//! The first experiment ([`tests::capsule_pimc_distill`]) A/Bs a ValueMc leaf
//! learned from **PIMC** self-play against one learned from **random** self-play
//! (the parked pipeline's only data source) and the hand-tuned **material** leaf
//! — testing the pivot's core hypothesis that on-distribution / strong-teacher
//! data yields a better cheap leaf.

use arcana_core::registry::CardRegistry;
use arcana_core::types::CardId;

use crate::deckeval::Deck;
use crate::search::{round_robin, RoundRobin, StatePolicy};

/// One contestant's aggregated result across the capsule.
#[derive(Clone, Debug)]
pub struct PolicyScore {
    pub name: String,
    /// Points (win 1, draw ½) summed over all opponents and all capsule decks.
    pub points: f32,
    /// Games played across all opponents and all capsule decks.
    pub games: u32,
    /// Mean point-rate in `[0, 1]` = `points / games`.
    pub point_rate: f32,
    /// Point-rate against each other contestant by name (deck-aggregated).
    pub vs: Vec<(String, f32)>,
}

impl PolicyScore {
    /// Point-rate against one named opponent (the held-out readout when
    /// `opponent` is a strong policy this one was not trained against).
    pub fn held_out_vs(&self, opponent: &str) -> Option<f32> {
        self.vs.iter().find(|(n, _)| n == opponent).map(|(_, r)| *r)
    }
}

/// Capsule-benchmark result: one [`PolicyScore`] per contestant, plus the decks
/// the yardstick ran on (source-auditable names) for provenance.
pub struct CapsuleYardstick {
    pub deck_names: Vec<String>,
    pub scores: Vec<PolicyScore>,
}

impl CapsuleYardstick {
    /// Contestants sorted by point-rate descending.
    pub fn ranking(&self) -> Vec<&PolicyScore> {
        let mut v: Vec<&PolicyScore> = self.scores.iter().collect();
        v.sort_by(|a, b| b.point_rate.partial_cmp(&a.point_rate).unwrap_or(std::cmp::Ordering::Equal));
        v
    }

    /// Human-readable table: point-rate, games, and per-opponent point-rates.
    pub fn format_table(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "capsule yardstick — {} decks: {}\n",
            self.deck_names.len(),
            self.deck_names.join(", ")
        ));
        let w = self.scores.iter().map(|p| p.name.len()).max().unwrap_or(8).max(8);
        for p in self.ranking() {
            s.push_str(&format!(
                "  {:<w$}  pr={:>6.3}  ({} games)   ",
                p.name, p.point_rate, p.games, w = w
            ));
            let vs: Vec<String> = p.vs.iter().map(|(n, r)| format!("vs {n}={r:.2}")).collect();
            s.push_str(&vs.join("  "));
            s.push('\n');
        }
        s
    }
}

/// Aggregate one deck's [`RoundRobin`] into per-contestant (points, games) and
/// per-opponent (points, games) tallies, indexed by contestant position.
fn accumulate(
    rr: &RoundRobin,
    points: &mut [f32],
    games: &mut [u32],
    vs_points: &mut [Vec<f32>],
    vs_games: &mut [Vec<u32>],
) {
    let n = rr.names.len();
    for i in 0..n {
        for j in 0..n {
            if i == j {
                continue;
            }
            let w = rr.wins[i][j] as f32;
            let d = rr.draws[i][j] as f32;
            let g = rr.wins[i][j] + rr.wins[j][i] + rr.draws[i][j];
            points[i] += w + 0.5 * d;
            games[i] += g;
            vs_points[i][j] += w + 0.5 * d;
            vs_games[i][j] += g;
        }
    }
}

/// Run the capsule-mirror round-robin: for each deck in `decks`, every
/// contestant plays that same deck (a mirror), then aggregate point-rates across
/// decks. `contestants` are `(name, policy-maker)` where the maker may close over
/// the *current deck* — so callers rebuild PIMC/leaf makers per deck (PIMC needs
/// the deck for determinization). See [`tests::capsule_pimc_distill`].
pub fn run_capsule_yardstick(
    decks: &[Deck],
    registry: &CardRegistry,
    make_contestants: &dyn Fn(&[CardId]) -> Vec<(String, Box<dyn Fn(u64) -> Box<dyn StatePolicy>>)>,
    games_per_pair: u32,
    max_steps: u32,
) -> CapsuleYardstick {
    assert!(!decks.is_empty(), "need at least one capsule deck");

    // `make_contestants` is called EXACTLY once per deck (it may train learned
    // leaves — expensive). The roster (names/order) must be stable across decks;
    // the makers rebuild per deck because PIMC determinization needs the deck.
    let mut names: Vec<String> = Vec::new();
    let mut points: Vec<f32> = Vec::new();
    let mut games: Vec<u32> = Vec::new();
    let mut vs_points: Vec<Vec<f32>> = Vec::new();
    let mut vs_games: Vec<Vec<u32>> = Vec::new();

    for (di, deck) in decks.iter().enumerate() {
        let owned = make_contestants(&deck.cards);
        let contestants: Vec<(&str, &dyn Fn(u64) -> Box<dyn StatePolicy>)> =
            owned.iter().map(|(nm, mk)| (nm.as_str(), mk.as_ref())).collect();
        let rr = round_robin(&contestants, &deck.cards, registry, games_per_pair, max_steps);
        // Per-deck progress (long PIMC runs: preserves partial signal on a kill).
        let per_g = games_per_pair.max(1) * (rr.names.len().max(1) as u32 - 1);
        let line: Vec<String> = (0..rr.names.len())
            .map(|i| {
                let pts: f32 = (0..rr.names.len())
                    .map(|j| rr.wins[i][j] as f32 + 0.5 * rr.draws[i][j] as f32)
                    .sum();
                format!("{}={:.2}", rr.names[i], pts / per_g as f32)
            })
            .collect();
        println!("  [deck {}/{}] {}: {}", di + 1, decks.len(), deck.name, line.join(" "));

        if names.is_empty() {
            let n = rr.names.len();
            names = rr.names.clone();
            points = vec![0.0; n];
            games = vec![0; n];
            vs_points = vec![vec![0.0; n]; n];
            vs_games = vec![vec![0; n]; n];
        } else {
            debug_assert_eq!(rr.names, names, "contestant roster must be stable across decks");
        }
        accumulate(&rr, &mut points, &mut games, &mut vs_points, &mut vs_games);
    }

    let n = names.len();
    let scores = (0..n)
        .map(|i| {
            let vs = (0..n)
                .filter(|&j| j != i && vs_games[i][j] > 0)
                .map(|j| (names[j].clone(), vs_points[i][j] / vs_games[i][j] as f32))
                .collect();
            PolicyScore {
                name: names[i].clone(),
                points: points[i],
                games: games[i],
                point_rate: if games[i] == 0 { 0.0 } else { points[i] / games[i] as f32 },
                vs,
            }
        })
        .collect();

    CapsuleYardstick { deck_names: decks.iter().map(|d| d.name.clone()).collect(), scores }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deck_corpus::decks_from_dir;
    use crate::deckeval::Deck;
    use crate::learn::{learn_value, learn_value_from_pimc_scores, learn_value_with_encoder};
    use crate::observation::{Encoder, IdentityEncoder};
    use crate::search::{
        MaterialValue, PimcPolicy, RandomStatePolicy, StatePolicy, ValueMcPolicy,
    };

    /// Load the source-auditable capsule decks from a seeds dir (each `*.txt` a
    /// Kaggle-source-id decklist). Only fully-covered 60-card lists are kept.
    fn load_capsule(dir: &str, reg: &CardRegistry) -> Vec<Deck> {
        decks_from_dir(dir, "PI", reg)
            .expect("read capsule seeds dir")
            .into_iter()
            .filter(|d| d.is_playable(60, 60))
            .map(|d| d.to_deck())
            .collect()
    }

    /// The decks a run plays: the one `index` (`CAP_DECK`) names, to run the
    /// capsule as one job a deck, or all of them when it is not set. An
    /// `index` that names no deck stops the run: playing every deck instead
    /// is a different experiment, five times over in an array of five jobs.
    fn decks_to_play(mut decks: Vec<Deck>, index: Option<&str>) -> Vec<Deck> {
        let Some(i) = crate::settings::parse::<usize>("CAP_DECK", index) else { return decks };
        assert!(i < decks.len(), "CAP_DECK={i} names no deck: there are {}", decks.len());
        vec![decks.swap_remove(i)]
    }

    fn three_decks() -> Vec<Deck> {
        ["a", "b", "c"].map(|n| Deck { name: n.into(), cards: Vec::new() }).into()
    }

    #[test]
    fn cap_deck_names_one_deck_and_all_play_without_it() {
        let names = |index| decks_to_play(three_decks(), index).into_iter().map(|d| d.name).collect::<Vec<_>>();
        assert_eq!(names(Some("1")), ["b"]);
        assert_eq!(names(None), ["a", "b", "c"]);
    }

    #[test]
    #[should_panic(expected = "CAP_DECK=\"1x\" is not a valid usize")]
    fn a_cap_deck_that_cannot_be_read_stops_the_run() {
        decks_to_play(three_decks(), Some("1x"));
    }

    #[test]
    #[should_panic(expected = "CAP_DECK=3 names no deck: there are 3")]
    fn a_cap_deck_past_the_last_stops_the_run() {
        decks_to_play(three_decks(), Some("3"));
    }

    /// FAST non-ignored smoke: the capsule yardstick aggregation is well-formed
    /// on two sample-deck mirrors under cheap policies (no external files, no
    /// PIMC). Guards the harness against bit-rot.
    #[test]
    fn capsule_yardstick_is_well_formed() {
        let reg = arcana_cards::build_catalog();
        let decks = vec![
            Deck { name: "mirrorA".into(), cards: crate::deckeval::sample_deck(&reg, 7) },
            Deck { name: "mirrorB".into(), cards: crate::deckeval::sample_deck(&reg, 3) },
        ];
        let make = |_deck: &[CardId]| -> Vec<(String, Box<dyn Fn(u64) -> Box<dyn StatePolicy>>)> {
            vec![
                (
                    "random".into(),
                    Box::new(|s: u64| Box::new(RandomStatePolicy::new(s)) as Box<dyn StatePolicy>)
                        as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-material".into(),
                    Box::new(|s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 4, 20, 8))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
            ]
        };
        let y = run_capsule_yardstick(&decks, &reg, &make, 2, 4000);
        assert_eq!(y.scores.len(), 2);
        for p in &y.scores {
            assert!((0.0..=1.0).contains(&p.point_rate), "pr out of range: {}", p.point_rate);
            assert!(p.games > 0, "no games for {}", p.name);
            // one opponent
            assert_eq!(p.vs.len(), 1, "{} should face 1 opponent", p.name);
        }
        assert!(y.format_table().contains("capsule yardstick"));
    }

    /// EXPERIMENT 1 — distill PIMC's distribution into a cheap ValueMc leaf.
    /// A/Bs, on the capsule, ValueMc leaves learned from PIMC self-play vs random
    /// self-play vs hand-tuned material, with random + PIMC as reference
    /// opponents. Held-out read: `vmc-learned-rand`'s point-rate vs PIMC (it was
    /// NOT trained on PIMC), and both learned leaves vs material.
    /// Env: CAPSULE_DIR (seeds dir), CAP_GAMES (per pair, default 8), CAP_TRAIN
    /// (self-play games per leaf per deck, default 20), CAP_NDECKS (default all),
    /// CAP_PIMC_SAMPLES/CAP (PIMC budget, default 12/120). Run in release:
    ///   CAPSULE_DIR=$(pwd)/docs/capsule-pioneer/seeds \
    ///   cargo test -p arcana-ai --release benchmark::tests::capsule_pimc_distill -- --ignored --nocapture
    #[test]
    #[ignore]
    fn capsule_pimc_distill() {
        let reg = arcana_cards::build_catalog();
        let dir = std::env::var("CAPSULE_DIR")
            .expect("set CAPSULE_DIR to docs/capsule-pioneer/seeds");
        let games: u32 = envu("CAP_GAMES", 8);
        let train: u32 = envu("CAP_TRAIN", 20);
        let pimc_samples: u32 = envu("CAP_PIMC_SAMPLES", 12);
        let pimc_cap: u32 = envu("CAP_PIMC_CAP", 120);
        let ndecks: usize = envu("CAP_NDECKS", 999) as usize;
        let max_steps = 4000u32;

        // The deck CAP_DECK names, else the first CAP_NDECKS.
        let one = crate::settings::var("CAP_DECK");
        let mut decks = decks_to_play(load_capsule(&dir, &reg), one.as_deref());
        if one.is_none() { decks.truncate(ndecks.max(1)); }
        println!(
            "capsule: {} decks — {}",
            decks.len(),
            decks.iter().map(|d| d.name.clone()).collect::<Vec<_>>().join(", ")
        );

        // Per capsule deck, build the contestant panel. The two learned leaves are
        // trained HERE (per deck) so each is on-distribution for its own mirror.
        // Capture the registry by shared reference (Copy) so `reg` itself is not
        // moved into the closure — the yardstick call below still borrows it.
        let reg_ref: &CardRegistry = &reg;
        let make = move |deck: &[CardId]| -> Vec<(String, Box<dyn Fn(u64) -> Box<dyn StatePolicy>>)> {
            let d = deck.to_vec();

            // PIMC maker for this deck (determinization needs the deck).
            let dp = d.clone();
            let pimc_mk = move |s: u64| -> Box<dyn StatePolicy> {
                Box::new(PimcPolicy::with_budget(
                    s, vec![dp.clone(), dp.clone()], pimc_samples, pimc_cap, 10,
                ))
            };

            // Leaf A: value learned from RANDOM self-play (the parked baseline).
            let lv_rand = learn_value(
                &d, reg_ref, train, max_steps,
                &|s| Box::new(RandomStatePolicy::new(s)),
                300, 0.3, 1e-4, 1,
            );
            // Leaf B: value learned from PIMC self-play (the pivot hypothesis).
            let dpp = d.clone();
            let lv_pimc = learn_value(
                &d, reg_ref, train, max_steps,
                &move |s| Box::new(PimcPolicy::with_budget(
                    s, vec![dpp.clone(), dpp.clone()], pimc_samples, pimc_cap, 10)),
                300, 0.3, 1e-4, 1,
            );

            let lv_rand_c = lv_rand.clone();
            let lv_pimc_c = lv_pimc.clone();
            vec![
                (
                    "random".into(),
                    Box::new(|s: u64| Box::new(RandomStatePolicy::new(s)) as Box<dyn StatePolicy>)
                        as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-material".into(),
                    Box::new(|s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-learned-rand".into(),
                    Box::new(move |s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(lv_rand_c.clone()), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-learned-pimc".into(),
                    Box::new(move |s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(lv_pimc_c.clone()), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "pimc".into(),
                    Box::new(move |s: u64| pimc_mk(s)) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
            ]
        };

        let y = run_capsule_yardstick(&decks, &reg, &make, games, max_steps);
        println!("\n{}", y.format_table());
        println!("\n# HELD-OUT READ (leaf vs an opponent it was NOT trained against):");
        for name in ["vmc-learned-rand", "vmc-learned-pimc"] {
            if let Some(p) = y.scores.iter().find(|p| p.name == name) {
                let vp = p.held_out_vs("pimc").unwrap_or(f32::NAN);
                let vm = p.held_out_vs("vmc-material").unwrap_or(f32::NAN);
                let teacher = if name.ends_with("pimc") { "pimc (NOT held-out)" } else { "random" };
                println!("  {name:<17} vs pimc={vp:.2}  vs material={vm:.2}  (teacher={teacher})");
            }
        }
    }

    /// EXPERIMENT 2 — card-identity ablation (representation vs target).
    /// Experiment 1 found distilling PIMC's *distribution* did not help; that
    /// isolates the failure to the value *representation* (a linear MC-outcome
    /// model over 123 identity-FREE aggregate features can't see synergy). This
    /// A/Bs two ValueMc leaves trained from the SAME random self-play at the SAME
    /// seed — the ONLY difference is the encoder: `basic` (123 features) vs `id`
    /// (123 + capsule card-identity counts over visible zones). Panel adds random,
    /// vmc-material, pimc as references.
    ///
    /// PRE-REGISTERED READOUT: (1) does `id` lift the learned leaf's point-rate
    /// over `basic`, especially on the synergy decks (Golgari Scales, Hardened
    /// Scales, UW Spirit)? (2) does `id` improve the held-out reads vs
    /// vmc-material and vs pimc? If `id` stays ~`basic` (~0.5), feature identity
    /// alone is not the lever, and the next move is dense target quality (distill
    /// PIMC's per-candidate VALUE, not terminal 0/½/1 outcomes).
    ///
    /// Env: CAPSULE_DIR, CAP_GAMES (12), CAP_TRAIN (30), CAP_PIMC_SAMPLES/CAP
    /// (12/120), CAP_DECK (single-deck index for parallel jobs). Release:
    ///   CAPSULE_DIR=$(pwd)/docs/capsule-pioneer/seeds \
    ///   cargo test -p arcana-ai --release benchmark::tests::capsule_identity_ablation -- --ignored --nocapture
    #[test]
    #[ignore]
    fn capsule_identity_ablation() {
        let reg = arcana_cards::build_catalog();
        let dir = std::env::var("CAPSULE_DIR")
            .expect("set CAPSULE_DIR to docs/capsule-pioneer/seeds");
        let games: u32 = envu("CAP_GAMES", 12);
        let train: u32 = envu("CAP_TRAIN", 30);
        let pimc_samples: u32 = envu("CAP_PIMC_SAMPLES", 12);
        let pimc_cap: u32 = envu("CAP_PIMC_CAP", 120);
        let max_steps = 4000u32;

        // Full capsule vocabulary (union of ALL seed decks) so the identity
        // encoder is capsule-local + identical across decks, regardless of CAP_DECK.
        let all = load_capsule(&dir, &reg);
        let vocab: Vec<CardId> = all.iter().flat_map(|d| d.cards.iter().copied()).collect();
        let id_enc = IdentityEncoder::from_card_ids(2, &vocab, &reg);
        println!(
            "identity vocab: {} cards; id-encoder dim {} (base 123 + {}*5 zones)",
            id_enc.vocab_len(), id_enc.dim(), id_enc.vocab_len()
        );

        let decks = decks_to_play(all, crate::settings::var("CAP_DECK").as_deref());
        println!(
            "capsule: {} decks — {}",
            decks.len(),
            decks.iter().map(|d| d.name.clone()).collect::<Vec<_>>().join(", ")
        );

        let reg_ref: &CardRegistry = &reg;
        let id_enc_c = id_enc.clone();
        let make = move |deck: &[CardId]| -> Vec<(String, Box<dyn Fn(u64) -> Box<dyn StatePolicy>>)> {
            let d = deck.to_vec();
            // BOTH leaves: identical random self-play data (same policy + same
            // seed=1), so ONLY the encoder differs — a clean representation A/B.
            let lv_basic = learn_value(
                &d, reg_ref, train, max_steps,
                &|s| Box::new(RandomStatePolicy::new(s)),
                300, 0.3, 1e-4, 1,
            );
            let lv_id = learn_value_with_encoder(
                &d, reg_ref, train, max_steps,
                &|s| Box::new(RandomStatePolicy::new(s)),
                300, 0.3, 1e-4, 1, id_enc_c.clone(),
            );

            let dp = d.clone();
            let lv_basic_c = lv_basic.clone();
            let lv_id_c = lv_id.clone();
            vec![
                (
                    "random".into(),
                    Box::new(|s: u64| Box::new(RandomStatePolicy::new(s)) as Box<dyn StatePolicy>)
                        as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-material".into(),
                    Box::new(|s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-learned-basic".into(),
                    Box::new(move |s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(lv_basic_c.clone()), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-learned-id".into(),
                    Box::new(move |s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(lv_id_c.clone()), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "pimc".into(),
                    Box::new(move |s: u64| {
                        Box::new(PimcPolicy::with_budget(
                            s, vec![dp.clone(), dp.clone()], pimc_samples, pimc_cap, 10,
                        )) as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
            ]
        };

        let y = run_capsule_yardstick(&decks, &reg, &make, games, max_steps);
        println!("\n{}", y.format_table());
        println!("\n# IDENTITY ABLATION (both leaves = random self-play, seed 1; only encoder differs):");
        for name in ["vmc-learned-basic", "vmc-learned-id"] {
            if let Some(p) = y.scores.iter().find(|p| p.name == name) {
                println!(
                    "  {name:<18} pr={:.3}  held-out vs material={:.2}  vs pimc={:.2}",
                    p.point_rate,
                    p.held_out_vs("vmc-material").unwrap_or(f32::NAN),
                    p.held_out_vs("pimc").unwrap_or(f32::NAN),
                );
            }
        }
        if let (Some(b), Some(i)) = (
            y.scores.iter().find(|p| p.name == "vmc-learned-basic"),
            y.scores.iter().find(|p| p.name == "vmc-learned-id"),
        ) {
            println!("  Δ(id − basic) point-rate = {:+.3}", i.point_rate - b.point_rate);
        }
    }

    /// EXPERIMENT 3 — dense PIMC-VALUE distillation (target lever).
    /// Experiments 1 (distribution) and 2 (representation) were both nulls,
    /// isolating the bottleneck to the TARGET: a linear fit to sparse terminal
    /// 0/½/1 MC outcomes. This A/Bs two BasicE2Encoder leaves over the SAME random
    /// self-play distribution — the only difference is the label:
    ///   - vmc-learned-basic: terminal MC outcome target ([`learn_value`]).
    ///   - vmc-learned-dense: PIMC best-action score target
    ///     ([`learn_value_from_pimc_scores`]) — one dense value per state.
    /// Panel adds random, vmc-material, pimc as references.
    ///
    /// PRE-REGISTERED READOUT: primary = mean point-rate + held-out vs
    /// vmc-material / pimc. SUCCESS = dense beats basic by a meaningful margin AND
    /// moves the held-out reads upward. FAILURE = dense stays ~0.48, meaning the
    /// issue is not distribution, representation, OR sparse labels alone — next
    /// blockers become linear capacity / search-leaf mismatch / PIMC target quality.
    /// CAVEAT: basic trains on all states of CAP_TRAIN full games (more rows);
    /// dense on <= CAP_DENSE_STATES PIMC-labeled states — row counts printed.
    ///
    /// Env: CAPSULE_DIR, CAP_GAMES (12), CAP_TRAIN (30, basic games),
    /// CAP_DENSE_STATES (600), CAP_DENSE_STRIDE (3), CAP_DENSE_GAMES (=CAP_TRAIN),
    /// CAP_PIMC_SAMPLES/CAP (12/120, both the dense teacher AND the panel pimc),
    /// CAP_DECK. Release:
    ///   CAPSULE_DIR=$(pwd)/docs/capsule-pioneer/seeds \
    ///   cargo test -p arcana-ai --release benchmark::tests::capsule_pimc_value_distill -- --ignored --nocapture
    #[test]
    #[ignore]
    fn capsule_pimc_value_distill() {
        let reg = arcana_cards::build_catalog();
        let dir = std::env::var("CAPSULE_DIR")
            .expect("set CAPSULE_DIR to docs/capsule-pioneer/seeds");
        let games: u32 = envu("CAP_GAMES", 12);
        let train: u32 = envu("CAP_TRAIN", 30);
        let dense_states: usize = envu("CAP_DENSE_STATES", 600) as usize;
        let dense_stride: u64 = envu("CAP_DENSE_STRIDE", 3) as u64;
        let dense_games: u32 = envu("CAP_DENSE_GAMES", train);
        let ps: u32 = envu("CAP_PIMC_SAMPLES", 12);
        let pc: u32 = envu("CAP_PIMC_CAP", 120);
        let max_steps = 4000u32;

        let decks = decks_to_play(load_capsule(&dir, &reg), crate::settings::var("CAP_DECK").as_deref());
        println!(
            "capsule: {} decks — {}",
            decks.len(),
            decks.iter().map(|d| d.name.clone()).collect::<Vec<_>>().join(", ")
        );

        let reg_ref: &CardRegistry = &reg;
        let make = move |deck: &[CardId]| -> Vec<(String, Box<dyn Fn(u64) -> Box<dyn StatePolicy>>)> {
            let d = deck.to_vec();
            // basic: random self-play, terminal MC outcome target (seed 1).
            let lv_basic = learn_value(
                &d, reg_ref, train, max_steps,
                &|s| Box::new(RandomStatePolicy::new(s)),
                300, 0.3, 1e-4, 1,
            );
            // dense: random self-play states, PIMC best-action value target (seed 1).
            let lv_dense = learn_value_from_pimc_scores(
                &d, reg_ref, dense_games, dense_states, dense_stride, max_steps,
                300, 0.3, 1e-4, ps, pc, 10, 1,
            );

            let dp = d.clone();
            let b = lv_basic.clone();
            let de = lv_dense.clone();
            vec![
                (
                    "random".into(),
                    Box::new(|s: u64| Box::new(RandomStatePolicy::new(s)) as Box<dyn StatePolicy>)
                        as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-material".into(),
                    Box::new(|s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-learned-basic".into(),
                    Box::new(move |s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(b.clone()), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "vmc-learned-dense".into(),
                    Box::new(move |s: u64| {
                        Box::new(ValueMcPolicy::with_budget(Box::new(de.clone()), s, 6, 25, 10))
                            as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
                (
                    "pimc".into(),
                    Box::new(move |s: u64| {
                        Box::new(PimcPolicy::with_budget(
                            s, vec![dp.clone(), dp.clone()], ps, pc, 10,
                        )) as Box<dyn StatePolicy>
                    }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                ),
            ]
        };

        let y = run_capsule_yardstick(&decks, &reg, &make, games, max_steps);
        println!("\n{}", y.format_table());
        println!("\n# DENSE DISTILL (both leaves = random self-play, seed 1, BasicE2Encoder; target differs):");
        for name in ["vmc-learned-basic", "vmc-learned-dense"] {
            if let Some(p) = y.scores.iter().find(|p| p.name == name) {
                println!(
                    "  {name:<18} pr={:.3}  held-out vs material={:.2}  vs pimc={:.2}",
                    p.point_rate,
                    p.held_out_vs("vmc-material").unwrap_or(f32::NAN),
                    p.held_out_vs("pimc").unwrap_or(f32::NAN),
                );
            }
        }
        if let (Some(b), Some(de)) = (
            y.scores.iter().find(|p| p.name == "vmc-learned-basic"),
            y.scores.iter().find(|p| p.name == "vmc-learned-dense"),
        ) {
            println!("  Δ(dense − basic) point-rate = {:+.3}", de.point_rate - b.point_rate);
        }
    }

    /// Games split into disjoint ranges of `g` and played apart give exactly
    /// `win_rate`'s totals: no state crosses from one game to the next, which
    /// is what lets a cluster run one pairing as many shards.
    #[test]
    fn pair_game_ranges_sum_to_win_rate() {
        use crate::search::{pair_game, win_rate, PairOutcome};
        let reg = arcana_cards::build_catalog();
        let (da, db) = (crate::deckeval::sample_deck(&reg, 7), crate::deckeval::sample_deck(&reg, 3));
        let ma = |s: u64| Box::new(RandomStatePolicy::new(s)) as Box<dyn StatePolicy>;
        let mb = |s: u64| {
            Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 2, 10, 4)) as Box<dyn StatePolicy>
        };
        let whole = win_rate(&da, &db, &reg, 6, 4000, &ma, &mb);
        let mut split = (0, 0, 0);
        for g in (3..6).chain(0..3) {
            match pair_game(&da, &db, &reg, g, 4000, &ma, &mb) {
                PairOutcome::AWin => split.0 += 1,
                PairOutcome::BWin => split.1 += 1,
                PairOutcome::Draw => split.2 += 1,
            }
        }
        assert_eq!(split, whole);
    }

    /// A2.0 — what one game costs on the capsule, to size cluster runs. For
    /// each capsule deck (or the one `CAP_DECK` names) it plays July's
    /// `vmc-material` (6 rollouts, depth 25, 10 candidates) in the mirror
    /// against PIMC at each budget in `CAP_TIMING_BUDGETS` (samples/cap,
    /// default `12/120,16/160,32/320`), and against itself, for
    /// `CAP_TIMING_GAMES` games each (default 4), games `CAP_TIMING_FIRST` on
    /// (default 0) of [`crate::search::pair_game`]'s schedule; `CAP_TIMING_MIRROR=0`
    /// drops the mirror, as A2.1's head-to-head does, and `CAP_TIMING_BUDGETS=none`
    /// drops the PIMC pairings. `CAP_TIMING_SAMPLED=1` adds A2.2's arm I:
    /// `vmc-material` rolling out from the true state (side `a`) against the
    /// same search at the same budget rolling out from sampled worlds
    /// ([`ValueMcPolicy::sampled_with_budget`], side `b`), pairing
    /// `vmc-material vs vmc-material-sampled`. One row per game:
    ///
    ///   `timing,<deck>,<pairing>,<game>,<outcome>,<seconds>`
    ///
    /// The outcome depends only on the commit and the seeds, so two machines at
    /// one commit print the same rows bar the seconds. Release:
    ///   CAPSULE_DIR=$(pwd)/docs/capsule-pioneer/seeds \
    ///   cargo test -p arcana-ai --release benchmark::tests::capsule_timing -- --ignored --nocapture
    #[test]
    #[ignore]
    fn capsule_timing() {
        use crate::search::{pair_game, PairOutcome};
        use std::time::Instant;
        let reg = arcana_cards::build_catalog();
        let dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR to docs/capsule-pioneer/seeds");
        let games = envu("CAP_TIMING_GAMES", 4) as u64;
        let first = envu("CAP_TIMING_FIRST", 0) as u64;
        let budgets_var = std::env::var("CAP_TIMING_BUDGETS")
            .unwrap_or_else(|_| "12/120,16/160,32/320".into());
        let budgets: Vec<(u32, u32)> = budgets_var
            .split(',')
            .filter(|_| budgets_var != "none")
            .map(|b| {
                let (s, c) = b.trim().split_once('/').expect("a budget is samples/cap");
                (s.parse().expect("samples"), c.parse().expect("cap"))
            })
            .collect();
        let max_steps = 4000u32;
        let decks = load_capsule(&dir, &reg);
        assert_eq!(decks.len(), 5, "the capsule has five playable decks");
        let decks = decks_to_play(decks, crate::settings::var("CAP_DECK").as_deref());
        let vmc = |s: u64| {
            Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 6, 25, 10)) as Box<dyn StatePolicy>
        };
        println!("timing,deck,pairing,game,outcome,seconds");
        for deck in &decks {
            let d = deck.cards.clone();
            let mut pairings: Vec<(String, Box<dyn Fn(u64) -> Box<dyn StatePolicy>>)> = budgets
                .iter()
                .map(|&(samples, cap)| {
                    let dp = d.clone();
                    (
                        format!("vmc-material vs pimc-{samples}/{cap}"),
                        Box::new(move |s: u64| {
                            Box::new(PimcPolicy::with_budget(s, vec![dp.clone(), dp.clone()], samples, cap, 10))
                                as Box<dyn StatePolicy>
                        }) as Box<dyn Fn(u64) -> Box<dyn StatePolicy>>,
                    )
                })
                .collect();
            if envu("CAP_TIMING_MIRROR", 1) != 0 {
                pairings.push(("vmc-material vs vmc-material".into(), Box::new(vmc)));
            }
            if envu("CAP_TIMING_SAMPLED", 0) != 0 {
                let dp = d.clone();
                pairings.push((
                    "vmc-material vs vmc-material-sampled".into(),
                    Box::new(move |s: u64| {
                        Box::new(ValueMcPolicy::sampled_with_budget(
                            Box::new(MaterialValue), s, 6, 25, 10, vec![dp.clone(), dp.clone()]))
                            as Box<dyn StatePolicy>
                    }),
                ));
            }
            for (name, opponent) in &pairings {
                for g in first..first + games {
                    let t = Instant::now();
                    let outcome = pair_game(&d, &d, &reg, g, max_steps, &vmc, opponent.as_ref());
                    let secs = t.elapsed().as_secs_f64();
                    let o = match outcome {
                        PairOutcome::AWin => "a",
                        PairOutcome::BWin => "b",
                        PairOutcome::Draw => "draw",
                    };
                    println!("timing,{},{name},{g},{o},{secs:.2}", deck.name);
                }
            }
        }
    }

    fn envu(k: &str, default: u32) -> u32 {
        crate::settings::or(k, default)
    }
}
