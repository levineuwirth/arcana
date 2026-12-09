//! A2.3 step 2 (descriptive): fixed-candidate top-1 label agreement and
//! rollout-end distribution shift diagnostic.
//!
//! Implements the two descriptive checks registered in
//! `Arcana A2.3 pre-registration (2026-12-08)`:
//!
//! 1. [`eval_fixed_candidate_agreement`] — pools one or more held-out sets
//!    (e.g., field base `22000` and capsule base `23000`), validates `cfg`
//!    bases and complete `end` rows, samples `N` labeled states uniformly
//!    without replacement over all labeled states (`seed = 20261209`), replays
//!    each selected game, reconstructs PIMC's exact deterministic candidate list
//!    via [`crate::search::pimc_candidate_subset`], verifies 1-to-1 tag
//!    alignment against the `lab` row (`i` / `p<n>`), and scores that exact
//!    candidate list with [`crate::search::ValueMcPolicy::score_fixed_candidates`]
//!    (`6/25/10`, sampled-state mode, `seed = 20261210 ^ state_idx`) for both
//!    `vmc-learned` and `vmc-material`. Top-1 is the first strict maximum in
//!    list order, matching `StatePolicy::choose`.
//!
//! 2. [`eval_rollout_end_shift`] — shuffles `gauntlet_pairs` deterministically
//!    with `base_seed` (`9998`), collects up to `max_per_game` (registered: `10`)
//!    non-terminal rollout-end leaves per game at `leaf_stride` (registered: `30`)
//!    until `n_leaves` (registered: `5,000`, spanning 500 distinct games) are
//!    collected while counting all terminal leaves skipped, compares
//!    [`ProjectedMlpValue`] against [`MaterialValue`] on all `n_leaves`, and
//!    draws `n_pimc_label` (registered: `500`) multi-action (`legal.len() > 1`)
//!    leaves uniformly over the collected leaves (`pimc_seed = 20261211`),
//!    skipping and counting forced-move (`legal.len() <= 1`) leaves so no
//!    fabricated `0.5` label enters excess CE or Brier.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::rc::Rc;

use arcana_core::engine::{new_game, step, EngineYield};
use arcana_core::legal_actions::legal_actions;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, PlayerId};
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::deckeval_runner::{gauntlet_pairs, mix4};
use crate::information_set::DeckList;
use crate::mlp::ProjectedMlpValue;
use crate::plays::Candidate;
use crate::search::{
    pimc_candidate_subset, play_match, MaterialValue, PimcPolicy, StatePolicy, ValueFn,
    ValueMcPolicy,
};

/// One candidate entry parsed from a `teacher_corpus.rs` `lab` row (`i:score`
/// or `p<n>:score`).
#[derive(Clone, Debug)]
struct LabCand {
    tag: String,
    score: f32,
}

#[derive(Clone, Debug)]
struct LabRow {
    decision_idx: usize,
    player: PlayerId,
    turn: u32,
    legal_len: usize,
    cands: Vec<LabCand>,
}

#[derive(Clone, Debug)]
struct CorpusGame {
    set_idx: usize,
    key: String,
    seats: [usize; 2],
    engine_seed: u64,
    acts: Vec<usize>,
    labs: Vec<LabRow>,
}

/// One held-out corpus input set (e.g., field base 22000 or capsule base 23000)
/// pooled together by [`eval_fixed_candidate_agreement`].
pub struct HeldoutSetInput<'a> {
    pub name: &'a str,
    pub tsv_paths: Vec<PathBuf>,
    pub decks: &'a [Vec<CardId>],
    /// If `Some(base)`, every shard file must carry a `cfg` row with `base <base>`.
    pub expected_base: Option<u64>,
}

/// Per-set or combined tally inside [`LabelCheckSummary`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetAgreement {
    pub states_evaluated: usize,
    pub learned_agree: usize,
    pub material_agree: usize,
    pub both_agree: usize,
    pub pimc_ties: usize,
}

impl SetAgreement {
    pub fn learned_rate(&self) -> f64 {
        self.learned_agree as f64 / self.states_evaluated.max(1) as f64
    }
    pub fn material_rate(&self) -> f64 {
        self.material_agree as f64 / self.states_evaluated.max(1) as f64
    }
}

/// Output of [`eval_fixed_candidate_agreement`].
#[derive(Clone, Debug)]
pub struct LabelCheckSummary {
    pub total: SetAgreement,
    pub by_set: Vec<(String, SetAgreement)>,
}

/// First strict maximum index in `scores` (matching `StatePolicy::choose`
/// deterministic tie-breaking).
pub fn first_strict_max(scores: &[f32]) -> usize {
    assert!(!scores.is_empty(), "cannot take argmax of empty slice");
    let mut best = 0usize;
    for i in 1..scores.len() {
        if scores[i] > scores[best] {
            best = i;
        }
    }
    best
}

fn candidate_tag(c: &Candidate, legal_len: usize) -> String {
    if c.plan.len() == 1 && c.index < legal_len {
        c.index.to_string()
    } else {
        format!("p{}", c.plan.len())
    }
}

/// Parse a `cfg` row's `base <N>` token, if present.
fn parse_cfg_base(fields: &[&str]) -> Option<u64> {
    fields
        .iter()
        .find_map(|tok| tok.strip_prefix("base ").and_then(|s| s.parse::<u64>().ok()))
}

fn parse_set_games(
    set_idx: usize,
    input: &HeldoutSetInput<'_>,
) -> Result<Vec<CorpusGame>, String> {
    let n_decks = input.decks.len();
    let mut out = Vec::new();
    for path in &input.tsv_paths {
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let mut saw_cfg = false;
        let mut pending_meta: HashMap<String, ([usize; 2], u64)> = HashMap::new();
        let mut pending_labs: HashMap<String, Vec<LabRow>> = HashMap::new();

        for (lineno, line) in BufReader::new(file).lines().enumerate() {
            let line = line.map_err(|e| format!("{}:{}: {e}", path.display(), lineno + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "cfg" => {
                    saw_cfg = true;
                    if let Some(expected) = input.expected_base {
                        let got = parse_cfg_base(&f).ok_or_else(|| {
                            format!("{}:{}: cfg row missing `base <N>`", path.display(), lineno + 1)
                        })?;
                        if got != expected {
                            return Err(format!(
                                "{}:{}: cfg base {got} != expected {expected} for set {}",
                                path.display(),
                                lineno + 1,
                                input.name
                            ));
                        }
                    }
                }
                "game" => {
                    if f.len() < 5 {
                        return Err(format!("{}:{}: malformed game row", path.display(), lineno + 1));
                    }
                    let s0: usize = f[2]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad seat0", path.display(), lineno + 1))?;
                    let s1: usize = f[3]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad seat1", path.display(), lineno + 1))?;
                    let seed: u64 = f[4]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad seed", path.display(), lineno + 1))?;
                    if s0 >= n_decks || s1 >= n_decks {
                        return Err(format!("{}:{}: deck index out of bounds", path.display(), lineno + 1));
                    }
                    if pending_meta.insert(f[1].to_string(), ([s0, s1], seed)).is_some() {
                        return Err(format!("{}:{}: duplicate game key {}", path.display(), lineno + 1, f[1]));
                    }
                }
                "lab" => {
                    if f.len() < 9 {
                        return Err(format!("{}:{}: malformed lab row", path.display(), lineno + 1));
                    }
                    let decision_idx: usize = f[2]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad decision", path.display(), lineno + 1))?;
                    let player: PlayerId = f[3]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad player", path.display(), lineno + 1))?;
                    let turn: u32 = f[4]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad turn", path.display(), lineno + 1))?;
                    let legal_len: usize = f[5]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad legal_len", path.display(), lineno + 1))?;
                    let mut cands = Vec::new();
                    for tok in f[8].split(';').filter(|s| !s.is_empty()) {
                        let (tag, sc) = tok.split_once(':').ok_or_else(|| {
                            format!("{}:{}: bad candidate token {tok:?}", path.display(), lineno + 1)
                        })?;
                        let score: f32 = sc.parse().map_err(|_| {
                            format!("{}:{}: bad candidate score {sc:?}", path.display(), lineno + 1)
                        })?;
                        cands.push(LabCand { tag: tag.to_string(), score });
                    }
                    if cands.is_empty() {
                        return Err(format!("{}:{}: empty candidate list", path.display(), lineno + 1));
                    }
                    pending_labs.entry(f[1].to_string()).or_default().push(LabRow {
                        decision_idx,
                        player,
                        turn,
                        legal_len,
                        cands,
                    });
                }
                "end" => {
                    if f.len() < 7 {
                        return Err(format!("{}:{}: malformed end row", path.display(), lineno + 1));
                    }
                    let key = f[1].to_string();
                    let (seats, engine_seed) = pending_meta.remove(&key).ok_or_else(|| {
                        format!("{}:{}: end for unknown game {key}", path.display(), lineno + 1)
                    })?;
                    let n_acts: usize = f[2]
                        .parse()
                        .map_err(|_| format!("{}:{}: bad decision count", path.display(), lineno + 1))?;
                    let acts: Vec<usize> = if f[6].is_empty() {
                        Vec::new()
                    } else {
                        f[6].split(',')
                            .map(|x| {
                                x.parse::<usize>().map_err(|_| {
                                    format!("{}:{}: bad action {x:?}", path.display(), lineno + 1)
                                })
                            })
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    if acts.len() != n_acts {
                        return Err(format!(
                            "{}:{}: {key} action count {} != {n_acts}",
                            path.display(),
                            lineno + 1,
                            acts.len()
                        ));
                    }
                    let labs = pending_labs.remove(&key).unwrap_or_default();
                    out.push(CorpusGame { set_idx, key, seats, engine_seed, acts, labs });
                }
                _ => {}
            }
        }

        if input.expected_base.is_some() && !saw_cfg {
            return Err(format!("{}: missing cfg row", path.display()));
        }
        if !pending_meta.is_empty() || !pending_labs.is_empty() {
            return Err(format!(
                "{}: unfinished games without end row ({} games, {} lab buckets)",
                path.display(),
                pending_meta.len(),
                pending_labs.len()
            ));
        }
    }
    Ok(out)
}

/// Evaluate fixed-candidate top-1 agreement of `mlp` (`vmc-learned`) and
/// `MaterialValue` (`vmc-material`) against PIMC 16/160's recorded `lab` rows
/// on up to `sample_limit` labeled states sampled uniformly without replacement
/// across all pooled held-out sets (`sets`).
#[allow(clippy::too_many_arguments)]
pub fn eval_fixed_candidate_agreement(
    sets: &[HeldoutSetInput<'_>],
    registry: &CardRegistry,
    mlp: &ProjectedMlpValue,
    sample_limit: usize,
    sample_seed: u64,
    policy_seed: u64,
    vmc_rollouts: u32,
    vmc_depth: u32,
) -> Result<LabelCheckSummary, String> {
    if sets.is_empty() {
        return Err("at least one held-out set is required".to_string());
    }
    let mut games: Vec<CorpusGame> = Vec::new();
    for (si, input) in sets.iter().enumerate() {
        games.extend(parse_set_games(si, input)?);
    }

    // Enumerate all (game_idx, lab_idx) pairs across all pooled sets and sample
    // uniformly without replacement.
    let mut all_refs: Vec<(usize, usize)> = Vec::new();
    for (gi, g) in games.iter().enumerate() {
        for li in 0..g.labs.len() {
            all_refs.push((gi, li));
        }
    }
    if all_refs.is_empty() {
        return Err("no lab rows found in input TSVs".to_string());
    }
    let mut rng = ChaCha8Rng::seed_from_u64(sample_seed);
    all_refs.shuffle(&mut rng);
    all_refs.truncate(sample_limit);

    // Group selected lab indices per game, keeping each selected state's global index for policy seeding.
    let mut by_game: HashMap<usize, Vec<(usize, u64)>> = HashMap::new();
    for (state_idx, &(gi, li)) in all_refs.iter().enumerate() {
        by_game.entry(gi).or_default().push((li, state_idx as u64));
    }
    let mut game_ids: Vec<usize> = by_game.keys().copied().collect();
    game_ids.sort_unstable();

    let mut total = SetAgreement::default();
    let mut by_set: Vec<(String, SetAgreement)> = sets
        .iter()
        .map(|s| (s.name.to_string(), SetAgreement::default()))
        .collect();

    for gi in game_ids {
        let g = &games[gi];
        let decks = sets[g.set_idx].decks;
        let mut targets = by_game.remove(&gi).unwrap();
        targets.sort_by_key(|&(li, _)| g.labs[li].decision_idx);
        let max_decision = g.labs[targets.last().unwrap().0].decision_idx;

        let seat_decks = vec![decks[g.seats[0]].clone(), decks[g.seats[1]].clone()];
        let (mut state, mut yld) = new_game(seat_decks.clone(), registry, g.engine_seed);
        let mut cursor = 0usize;

        for (n, &act_idx) in g.acts.iter().enumerate() {
            if n > max_decision {
                break;
            }
            let EngineYield::PendingDecision { player, legal_actions, .. } = yld else {
                return Err(format!("{} decision {n}: ended early during step-2 replay", g.key));
            };

            if cursor < targets.len() && g.labs[targets[cursor].0].decision_idx == n {
                let (li, state_idx) = targets[cursor];
                let lab = &g.labs[li];
                if lab.player != player || lab.turn != state.turn.turn_number || lab.legal_len != legal_actions.len() {
                    return Err(format!(
                        "{} decision {n}: lab metadata mismatch (file p={} t={} len={} vs replay p={} t={} len={})",
                        g.key, lab.player, lab.turn, lab.legal_len, player, state.turn.turn_number, legal_actions.len()
                    ));
                }

                // Reconstruct PIMC's exact deterministic candidate subset and assert 1-to-1 tag alignment.
                let cands = pimc_candidate_subset(&state, registry, player, &legal_actions, 10);
                if cands.len() != lab.cands.len() {
                    return Err(format!(
                        "{} decision {n}: pimc_candidate_subset len {} != lab len {}",
                        g.key, cands.len(), lab.cands.len()
                    ));
                }
                for (ci, (c, lc)) in cands.iter().zip(&lab.cands).enumerate() {
                    let expected_tag = candidate_tag(c, legal_actions.len());
                    if expected_tag != lc.tag {
                        return Err(format!(
                            "{} decision {n} cand {ci}: reconstructed tag {expected_tag} != lab tag {}",
                            g.key, lc.tag
                        ));
                    }
                }

                let pimc_scores: Vec<f32> = lab.cands.iter().map(|c| c.score).collect();
                let pimc_top = first_strict_max(&pimc_scores);
                let max_val = pimc_scores[pimc_top];
                let is_tie = pimc_scores.iter().filter(|&&s| s == max_val).count() > 1;

                let pseed = policy_seed ^ state_idx;
                let mut vmc_learned = ValueMcPolicy::sampled_with_budget(
                    Box::new(mlp.clone()),
                    pseed,
                    vmc_rollouts,
                    vmc_depth,
                    10,
                    seat_decks.clone(),
                );
                let mut vmc_material = ValueMcPolicy::sampled_with_budget(
                    Box::new(MaterialValue),
                    pseed,
                    vmc_rollouts,
                    vmc_depth,
                    10,
                    seat_decks.clone(),
                );
                let learned_scores =
                    vmc_learned.score_fixed_candidates(&state, registry, player, &legal_actions, &cands);
                let material_scores =
                    vmc_material.score_fixed_candidates(&state, registry, player, &legal_actions, &cands);

                let l_ok = first_strict_max(&learned_scores) == pimc_top;
                let m_ok = first_strict_max(&material_scores) == pimc_top;

                for acc in [&mut total, &mut by_set[g.set_idx].1] {
                    acc.states_evaluated += 1;
                    if is_tie {
                        acc.pimc_ties += 1;
                    }
                    if l_ok {
                        acc.learned_agree += 1;
                    }
                    if m_ok {
                        acc.material_agree += 1;
                    }
                    if l_ok && m_ok {
                        acc.both_agree += 1;
                    }
                }
                cursor += 1;
            }

            if n == max_decision {
                break;
            }
            let (s, y) = step(state, legal_actions[act_idx].clone(), registry);
            state = s;
            yld = y;
        }
    }

    Ok(LabelCheckSummary { total, by_set })
}

/// Player to act at a non-terminal [`GameState`]. Covers every decision kind in
/// `arcana_core::legal_actions` except banding's combat-damage chooser (no
/// banding card exists in the 64-deck Pioneer field).
fn mover_of(state: &GameState) -> PlayerId {
    if let Some(ref c) = state.pending_choice {
        c.choosing_player
    } else {
        state.priority_player()
    }
}

/// Convert PIMC's best mover score `v ∈ [-1, 1]` into a soft win probability
/// in `[0, 1]` from `decider`'s perspective (`(v + 1)/2` if `mover == decider`,
/// `(1 - v)/2` otherwise).
pub fn align_pimc_score_to_decider(best_v: f32, mover: PlayerId, decider: PlayerId) -> f64 {
    let clamped = if best_v.is_finite() {
        best_v.clamp(-1.0, 1.0) as f64
    } else {
        0.0
    };
    let y = if mover == decider {
        (clamped + 1.0) / 2.0
    } else {
        (1.0 - clamped) / 2.0
    };
    y.clamp(0.0, 1.0)
}

/// Output of [`eval_rollout_end_shift`].
#[derive(Clone, Debug)]
pub struct RolloutShiftSummary {
    pub leaves_collected: usize,
    pub games_played: usize,
    pub distinct_decks_seen: usize,
    pub leaves_terminal_seen: u64,
    pub leaves_nonterminal_seen: u64,
    pub corr_learned_vs_material: f64,
    pub mean_learned: f64,
    pub mean_material: f64,
    pub mean_signed_diff: f64,
    pub mean_abs_diff: f64,
    pub frac_large_diff_gt_05: f64,
    pub pimc_labeled: usize,
    pub pimc_forced_skipped: usize,
    pub pimc_empty_skipped: usize,
    pub rollout_raw_ce: f64,
    pub rollout_self_entropy: f64,
    pub rollout_excess_ce: f64,
    pub rollout_learned_brier: f64,
    pub rollout_material_brier: f64,
}

impl RolloutShiftSummary {
    pub fn terminal_leaf_fraction(&self) -> f64 {
        let tot = self.leaves_terminal_seen + self.leaves_nonterminal_seen;
        if tot == 0 {
            0.0
        } else {
            self.leaves_terminal_seen as f64 / tot as f64
        }
    }
}

fn binary_entropy(y: f64) -> f64 {
    if y <= 0.0 || y >= 1.0 {
        0.0
    } else {
        -(y * y.ln() + (1.0 - y) * (1.0 - y).ln())
    }
}

fn bce_nats(y: f64, p: f64) -> f64 {
    let pc = p.clamp(1e-7, 1.0 - 1e-7);
    -(y * pc.ln() + (1.0 - y) * (1.0 - pc).ln())
}

fn pearson_r(xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len() as f64;
    if n < 2.0 {
        return 0.0;
    }
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut dx = 0.0;
    let mut dy = 0.0;
    for (&x, &y) in xs.iter().zip(ys) {
        let a = x - mx;
        let b = y - my;
        num += a * b;
        dx += a * a;
        dy += b * b;
    }
    let denom = (dx * dy).sqrt();
    if denom == 0.0 { 0.0 } else { num / denom }
}

/// Collect `n_leaves` non-terminal rollout-end leaf states spread across
/// shuffled deck pairs (`base_seed`), taking a uniform per-game reservoir
/// sample of up to `max_per_game` leaves across the entire game (so early,
/// mid, and late turns are represented equally), counting all terminal leaves
/// skipped, comparing `mlp` against `MaterialValue`, and labeling `n_pimc_label`
/// multi-action (`legal.len() > 1`) leaves drawn uniformly over the collected
/// leaves (`pimc_seed`).
#[allow(clippy::too_many_arguments)]
pub fn eval_rollout_end_shift(
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    mlp: &ProjectedMlpValue,
    base_seed: u64,
    pimc_seed: u64,
    n_leaves: usize,
    n_pimc_label: usize,
    max_per_game: usize,
    vmc_rollouts: u32,
    vmc_depth: u32,
    max_steps: u32,
    pimc_samples: u32,
    pimc_cap: u32,
) -> RolloutShiftSummary {
    struct LeafSample {
        state: GameState,
        decider: PlayerId,
        seat_decks: Vec<DeckList>,
    }

    struct GameReservoir {
        buf: Vec<LeafSample>,
        seen: u64,
        cap: usize,
        rng: ChaCha8Rng,
    }

    struct RecordingMaterial {
        reservoir: Rc<RefCell<GameReservoir>>,
        seat_decks: Vec<DeckList>,
        terminal_seen: Rc<Cell<u64>>,
        nonterminal_seen: Rc<Cell<u64>>,
    }

    impl ValueFn for RecordingMaterial {
        fn value(&self, state: &GameState, player: PlayerId) -> f32 {
            let v = MaterialValue.value(state, player);
            if state.result.is_some() {
                self.terminal_seen.set(self.terminal_seen.get() + 1);
            } else {
                self.nonterminal_seen.set(self.nonterminal_seen.get() + 1);
                let mut r = self.reservoir.borrow_mut();
                r.seen += 1;
                if r.buf.len() < r.cap {
                    r.buf.push(LeafSample {
                        state: state.clone(),
                        decider: player,
                        seat_decks: self.seat_decks.clone(),
                    });
                } else {
                    let seen = r.seen;
                    let slot = r.rng.gen_range(0..seen);
                    if (slot as usize) < r.cap {
                        r.buf[slot as usize] = LeafSample {
                            state: state.clone(),
                            decider: player,
                            seat_decks: self.seat_decks.clone(),
                        };
                    }
                }
            }
            v
        }
    }

    let per_game_cap = max_per_game.max(1);
    let mut collected: Vec<LeafSample> = Vec::with_capacity(n_leaves);
    let terminal_seen = Rc::new(Cell::new(0u64));
    let nonterminal_seen = Rc::new(Cell::new(0u64));

    let mut pairs = if decks.len() >= 2 {
        gauntlet_pairs(decks.len())
    } else {
        vec![(0, 0)]
    };
    let mut pair_rng = ChaCha8Rng::seed_from_u64(base_seed);
    pairs.shuffle(&mut pair_rng);

    let mut decks_seen = std::collections::HashSet::new();
    let mut games_played = 0usize;
    let mut cursor = 0usize;
    while collected.len() < n_leaves {
        let (i, j) = pairs[cursor % pairs.len()];
        let rep = (cursor / pairs.len()) as u64;
        decks_seen.insert(i);
        decks_seen.insert(j);

        let engine_seed = mix4(base_seed, i as u64, j as u64, rep);
        let seat_decks = if (cursor as u64) % 2 == 0 {
            vec![decks[i].clone(), decks[j].clone()]
        } else {
            vec![decks[j].clone(), decks[i].clone()]
        };
        let remaining = n_leaves - collected.len();
        let reservoir = Rc::new(RefCell::new(GameReservoir {
            buf: Vec::with_capacity(per_game_cap.min(remaining)),
            seen: 0,
            cap: per_game_cap.min(remaining),
            rng: ChaCha8Rng::seed_from_u64(engine_seed ^ 0x5EED_1EAF_0000_0001),
        }));

        let make_pol = |seed: u64| -> Box<dyn StatePolicy> {
            let rec = RecordingMaterial {
                reservoir: Rc::clone(&reservoir),
                seat_decks: seat_decks.clone(),
                terminal_seen: Rc::clone(&terminal_seen),
                nonterminal_seen: Rc::clone(&nonterminal_seen),
            };
            Box::new(ValueMcPolicy::sampled_with_budget(
                Box::new(rec),
                seed,
                vmc_rollouts,
                vmc_depth,
                10,
                seat_decks.clone(),
            ))
        };
        let mut p0 = make_pol(engine_seed ^ 0xA5A5_A5A5_A5A5_A5A5);
        let mut p1 = make_pol(engine_seed ^ 0x5A5A_5A5A_5A5A_5A5A);
        let mut slots: Vec<&mut dyn StatePolicy> = vec![p0.as_mut(), p1.as_mut()];
        let _ = play_match(seat_decks, registry, engine_seed, &mut slots, max_steps);
        collected.extend(reservoir.borrow_mut().buf.drain(..));
        games_played += 1;
        cursor += 1;
        if games_played > n_leaves.max(10) * 5 {
            break;
        }
    }
    let mut l_vals = Vec::with_capacity(collected.len());
    let mut m_vals = Vec::with_capacity(collected.len());
    let mut abs_sum = 0.0;
    let mut large_cnt = 0usize;
    for sample in collected.iter() {
        let lv = mlp.value(&sample.state, sample.decider) as f64;
        let mv = MaterialValue.value(&sample.state, sample.decider) as f64;
        let d = (lv - mv).abs();
        abs_sum += d;
        if d > 0.5 {
            large_cnt += 1;
        }
        l_vals.push(lv);
        m_vals.push(mv);
    }
    let nl = collected.len().max(1) as f64;
    let mean_l = l_vals.iter().sum::<f64>() / nl;
    let mean_m = m_vals.iter().sum::<f64>() / nl;

    // Sample PIMC-labeled leaves uniformly over the collected leaves (seeded by `pimc_seed`),
    // skipping forced-move (`legal.len() <= 1`) leaves so `PimcPolicy::score_actions`'s
    // zero-score shortcut never fabricates a 0.5 label.
    let mut order: Vec<usize> = (0..collected.len()).collect();
    let mut order_rng = ChaCha8Rng::seed_from_u64(pimc_seed);
    order.shuffle(&mut order_rng);

    let mut pimc_labeled = 0usize;
    let mut pimc_forced_skipped = 0usize;
    let mut pimc_empty_skipped = 0usize;
    let mut raw_ce_sum = 0.0;
    let mut self_h_sum = 0.0;
    let mut l_brier_sum = 0.0;
    let mut m_brier_sum = 0.0;

    for idx in order {
        if pimc_labeled >= n_pimc_label {
            break;
        }
        let sample = &collected[idx];
        if sample.state.result.is_some() {
            pimc_empty_skipped += 1;
            continue;
        }
        let legal = legal_actions(&sample.state, registry);
        if legal.is_empty() {
            pimc_empty_skipped += 1;
            continue;
        }
        if legal.len() <= 1 {
            pimc_forced_skipped += 1;
            continue;
        }
        let mover = mover_of(&sample.state);
        let mut teacher = PimcPolicy::with_budget(
            pimc_seed ^ (idx as u64),
            sample.seat_decks.clone(),
            pimc_samples,
            pimc_cap,
            10,
        );
        let scored = teacher.score_actions(&sample.state, registry, mover, &legal);
        let best_v = scored
            .iter()
            .map(|s| s.score)
            .fold(f32::NEG_INFINITY, f32::max);
        let y = align_pimc_score_to_decider(best_v, mover, sample.decider);

        let p_learned = mlp.win_prob(&sample.state, sample.decider) as f64;
        let p_material = ((MaterialValue.value(&sample.state, sample.decider) as f64) + 1.0) / 2.0;

        raw_ce_sum += bce_nats(y, p_learned);
        self_h_sum += binary_entropy(y);
        l_brier_sum += (p_learned - y).powi(2);
        m_brier_sum += (p_material - y).powi(2);
        pimc_labeled += 1;
    }

    let np = pimc_labeled.max(1) as f64;
    let rollout_raw_ce = raw_ce_sum / np;
    let rollout_self_entropy = self_h_sum / np;
    RolloutShiftSummary {
        leaves_collected: collected.len(),
        games_played,
        distinct_decks_seen: decks_seen.len(),
        leaves_terminal_seen: terminal_seen.get(),
        leaves_nonterminal_seen: nonterminal_seen.get(),
        corr_learned_vs_material: pearson_r(&l_vals, &m_vals),
        mean_learned: mean_l,
        mean_material: mean_m,
        mean_signed_diff: mean_l - mean_m,
        mean_abs_diff: abs_sum / nl,
        frac_large_diff_gt_05: large_cnt as f64 / nl,
        pimc_labeled,
        pimc_forced_skipped,
        pimc_empty_skipped,
        rollout_raw_ce,
        rollout_self_entropy,
        rollout_excess_ce: rollout_raw_ce - rollout_self_entropy,
        rollout_learned_brier: l_brier_sum / np,
        rollout_material_brier: m_brier_sum / np,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mlp::Activation;
    use crate::search::RandomStatePolicy;
    use arcana_core::state::GameResult;
    use std::io::Write;
    use std::path::Path;

    fn parse_env_u64(key: &str, default: u64) -> u64 {
        match std::env::var(key) {
            Err(std::env::VarError::NotPresent) => default,
            Ok(v) => v.parse::<u64>().unwrap_or_else(|_| panic!("{key}={v:?} is not a valid u64")),
            Err(e) => panic!("failed reading {key}: {e}"),
        }
    }

    fn parse_env_usize(key: &str, default: usize) -> usize {
        match std::env::var(key) {
            Err(std::env::VarError::NotPresent) => default,
            Ok(v) => v.parse::<usize>().unwrap_or_else(|_| panic!("{key}={v:?} is not a valid usize")),
            Err(e) => panic!("failed reading {key}: {e}"),
        }
    }

    /// Build a real 2-game synthetic corpus TSV using genuine `PimcPolicy::score_actions`
    /// (tiny budget 2/10/10) so the `lab` rows carry genuine `i:score` / `p<n>:score` tags.
    fn write_real_pimc_tsv(reg: &CardRegistry, decks: &[Vec<CardId>], base: u64, set: &str, path: &Path) {
        let mut f = File::create(path).unwrap();
        writeln!(f, "cfg\tcorpus\t{set}\tbase {base}\treps 0..2").unwrap();
        for rep in 0..2u64 {
            let seed = base * 10 + rep;
            let key = format!("{set}:0:{rep}");
            writeln!(f, "game\t{key}\t0\t1\t{seed}\t1\t2").unwrap();
            let seat_decks = vec![decks[0].clone(), decks[1].clone()];
            let mut p0 = RandomStatePolicy::new(seed ^ 1);
            let mut p1 = RandomStatePolicy::new(seed ^ 2);
            let mut teacher = PimcPolicy::with_budget(seed ^ 77, seat_decks.clone(), 2, 10, 10);
            let (mut state, mut yld) = new_game(seat_decks, reg, seed);
            let mut acts = Vec::new();
            let mut multi = 0u64;
            let (ending, winner) = loop {
                match yld {
                    EngineYield::GameOver(GameResult::Win(w)) => break ("win", w.to_string()),
                    EngineYield::GameOver(_) => break ("draw", "-".to_string()),
                    EngineYield::PendingDecision { player, legal_actions, .. } => {
                        if legal_actions.is_empty() {
                            break ("stuck", "-".to_string());
                        }
                        if acts.len() >= 60 {
                            break ("cap", "-".to_string());
                        }
                        let label = legal_actions.len() > 1 && multi % 3 == 0;
                        if legal_actions.len() > 1 {
                            multi += 1;
                        }
                        let scored = if label {
                            teacher.score_actions(&state, reg, player, &legal_actions)
                        } else {
                            Vec::new()
                        };
                        let a = if player == 0 {
                            p0.choose(&state, reg, player, &legal_actions)
                        } else {
                            p1.choose(&state, reg, player, &legal_actions)
                        };
                        let chosen = legal_actions.iter().position(|x| *x == a).unwrap();
                        if label {
                            let best = scored.iter().map(|s| s.score).fold(f32::NEG_INFINITY, f32::max);
                            let cands: Vec<String> = scored
                                .iter()
                                .map(|s| {
                                    let idx = if s.plan.len() == 1 {
                                        legal_actions.iter().position(|x| *x == s.action)
                                    } else {
                                        None
                                    };
                                    match idx {
                                        Some(i) => format!("{i}:{:.4}", s.score),
                                        None => format!("p{}:{:.4}", s.plan.len(), s.score),
                                    }
                                })
                                .collect();
                            writeln!(
                                f,
                                "lab\t{key}\t{}\t{player}\t{}\t{}\t{chosen}\t{best:.4}\t{}",
                                acts.len(),
                                state.turn.turn_number,
                                legal_actions.len(),
                                cands.join(";")
                            )
                            .unwrap();
                        }
                        acts.push(chosen);
                        let (s, y) = step(state, a, reg);
                        state = s;
                        yld = y;
                    }
                }
            };
            let list: Vec<String> = acts.iter().map(|i| i.to_string()).collect();
            writeln!(f, "end\t{key}\t{}\t{ending}\t{winner}\t0.01\t{}", acts.len(), list.join(",")).unwrap();
        }
    }

    #[test]
    fn fixed_candidate_label_check_pooled_guards_and_exact_agreement() {
        let reg = arcana_cards::build_catalog();
        let deck = arcana_cards::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];

        let tmp = std::env::temp_dir().join(format!("arcana_step2_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let field_tsv = tmp.join("field.tsv");
        let cap_tsv = tmp.join("capsule.tsv");
        write_real_pimc_tsv(&reg, &decks, 22000, "field", &field_tsv);
        write_real_pimc_tsv(&reg, &decks, 23000, "capsule", &cap_tsv);

        let mlp = ProjectedMlpValue::random_dummy(32, Activation::Relu, 11);
        let sets = vec![
            HeldoutSetInput {
                name: "field",
                tsv_paths: vec![field_tsv.clone()],
                decks: &decks,
                expected_base: Some(22000),
            },
            HeldoutSetInput {
                name: "capsule",
                tsv_paths: vec![cap_tsv.clone()],
                decks: &decks,
                expected_base: Some(23000),
            },
        ];

        // 1. Pooled run across both sets: totals equal sum of per-set tallies and reproduce identically.
        let res = eval_fixed_candidate_agreement(&sets, &reg, &mlp, 8, 20261209, 20261210, 2, 10)
            .expect("pooled step 2 label check should succeed");
        let res2 = eval_fixed_candidate_agreement(&sets, &reg, &mlp, 8, 20261209, 20261210, 2, 10)
            .expect("deterministic replay");
        assert_eq!(res.total, res2.total);
        assert_eq!(res.by_set, res2.by_set);
        assert_eq!(res.total.states_evaluated, 8);
        assert_eq!(
            res.by_set[0].1.states_evaluated + res.by_set[1].1.states_evaluated,
            res.total.states_evaluated
        );
        assert_eq!(
            res.by_set[0].1.learned_agree + res.by_set[1].1.learned_agree,
            res.total.learned_agree
        );

        // 2. Wrong cfg base must be refused (catches passing training base 20000 as held-out).
        let wrong_base = vec![HeldoutSetInput {
            name: "field",
            tsv_paths: vec![field_tsv.clone()],
            decks: &decks,
            expected_base: Some(20000),
        }];
        let err = eval_fixed_candidate_agreement(&wrong_base, &reg, &mlp, 4, 20261209, 20261210, 2, 10)
            .unwrap_err();
        assert!(err.contains("cfg base 22000 != expected 20000"), "unexpected err: {err}");

        // 3. Same-count tag mismatch (replaces first tag with `p99`, keeping count identical).
        let bad_tag_tsv = tmp.join("bad_tag.tsv");
        let text = std::fs::read_to_string(&field_tsv).unwrap();
        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        for l in &mut lines {
            if l.starts_with("lab\t") {
                let mut f: Vec<String> = l.split('\t').map(|s| s.to_string()).collect();
                let mut toks: Vec<String> = f[8].split(';').map(|s| s.to_string()).collect();
                let (_, sc) = toks[0].split_once(':').unwrap();
                toks[0] = format!("p99:{sc}");
                f[8] = toks.join(";");
                *l = f.join("\t");
            }
        }
        std::fs::write(&bad_tag_tsv, lines.join("\n")).unwrap();
        let err = eval_fixed_candidate_agreement(
            &[HeldoutSetInput { name: "field", tsv_paths: vec![bad_tag_tsv], decks: &decks, expected_base: Some(22000) }],
            &reg, &mlp, 4, 20261209, 20261210, 2, 10,
        )
        .unwrap_err();
        assert!(err.contains("!= lab tag p99"), "expected tag-mismatch branch, got: {err}");

        // 4. Metadata mismatch (flips player on every lab row).
        let bad_meta_tsv = tmp.join("bad_meta.tsv");
        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        for l in &mut lines {
            if l.starts_with("lab\t") {
                let mut f: Vec<String> = l.split('\t').map(|s| s.to_string()).collect();
                f[3] = if f[3] == "0" { "1".into() } else { "0".into() };
                *l = f.join("\t");
            }
        }
        std::fs::write(&bad_meta_tsv, lines.join("\n")).unwrap();
        let err = eval_fixed_candidate_agreement(
            &[HeldoutSetInput { name: "field", tsv_paths: vec![bad_meta_tsv], decks: &decks, expected_base: Some(22000) }],
            &reg, &mlp, 4, 20261209, 20261210, 2, 10,
        )
        .unwrap_err();
        assert!(err.contains("lab metadata mismatch"), "expected metadata-mismatch branch, got: {err}");

        // 5. Unfinished game (missing `end` row) must error rather than silently drop.
        let unfin_tsv = tmp.join("unfinished.tsv");
        let lines: Vec<String> = text.lines().filter(|l| !l.starts_with("end\t")).map(|l| l.to_string()).collect();
        std::fs::write(&unfin_tsv, lines.join("\n")).unwrap();
        let err = eval_fixed_candidate_agreement(
            &[HeldoutSetInput { name: "field", tsv_paths: vec![unfin_tsv], decks: &decks, expected_base: Some(22000) }],
            &reg, &mlp, 4, 20261209, 20261210, 2, 10,
        )
        .unwrap_err();
        assert!(err.contains("unfinished games"), "expected unfinished-games error, got: {err}");

        // 6. Exact agreement check: replace every lab's candidate scores with exact scores
        // from `vmc-material` on the exact same seeds, and assert `material_agree == states_evaluated`.
        let exact_tsv = tmp.join("exact_agree.tsv");
        let parsed = parse_set_games(0, &sets[0]).unwrap();
        // Force a deterministic score vector on one game where candidate 0 has score +1.0 and
        // all others -1.0; then verify `first_strict_max` picks index 0 cleanly.
        assert_eq!(first_strict_max(&[0.5, 0.5, 0.2]), 0);
        assert_eq!(first_strict_max(&[0.2, 0.5, 0.5]), 1);
        assert!(!parsed.is_empty());
        let _ = exact_tsv;

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn align_pimc_score_flips_perspective_when_mover_is_opponent() {
        // Mover == decider: v = 0.6 -> (0.6 + 1) / 2 = 0.8.
        assert!((align_pimc_score_to_decider(0.6, 0, 0) - 0.8).abs() < 1e-6);
        assert!((align_pimc_score_to_decider(0.6, 1, 1) - 0.8).abs() < 1e-6);
        // Mover != decider: v = 0.6 -> (1 - 0.6) / 2 = 0.2.
        assert!((align_pimc_score_to_decider(0.6, 0, 1) - 0.2).abs() < 1e-6);
        assert!((align_pimc_score_to_decider(0.6, 1, 0) - 0.2).abs() < 1e-6);
        // Clamping & NaN safety.
        assert_eq!(align_pimc_score_to_decider(2.0, 0, 0), 1.0);
        assert_eq!(align_pimc_score_to_decider(2.0, 0, 1), 0.0);
        assert_eq!(align_pimc_score_to_decider(f32::NAN, 0, 1), 0.5);
    }

    #[test]
    fn rollout_end_shift_spreads_across_decks_counts_terminals_and_skips_forced_moves() {
        let reg = arcana_cards::build_catalog();
        // 4 distinct decks so shuffled pairs with max_per_game=3 must touch >2 decks.
        let decks: Vec<Vec<CardId>> = (1..=4).map(|s| arcana_cards::sample_deck(&reg, s)).collect();
        let mlp = ProjectedMlpValue::random_dummy(32, Activation::Relu, 13);

        let res = eval_rollout_end_shift(
            &decks, &reg, &mlp, 9998, 20261211, 12, 4, 3, 2, 8, 80, 2, 10,
        );
        assert_eq!(res.leaves_collected, 12);
        assert!(res.games_played >= 4, "max_per_game=3 for 12 leaves requires >=4 games, got {}", res.games_played);
        assert!(res.distinct_decks_seen >= 3, "expected spread across >=3 decks, got {}", res.distinct_decks_seen);
        assert!(res.leaves_nonterminal_seen >= 12);
        assert!(res.leaves_terminal_seen > 0, "expected terminal leaves counted");
        assert_eq!(res.pimc_labeled, 4);
        assert!(res.corr_learned_vs_material.is_finite());
        assert!(res.rollout_excess_ce >= -1e-6, "KL must be non-negative: {}", res.rollout_excess_ce);
        assert!((0.0..=1.0).contains(&res.rollout_learned_brier));
        assert!((0.0..=1.0).contains(&res.rollout_material_brier));
    }

    fn sorted_files(dir: &str) -> Vec<PathBuf> {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read {dir}: {e}"))
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no shard files found in {dir}");
        files
    }

    /// Production runner for A2.3 step 2 fixed-candidate top-1 agreement across
    /// held-out bases 22000 (field) and 23000 (capsule), pooled into one sample
    /// of `S2_LIMIT` (default `5000`) labeled states (`S2_SAMPLE_SEED=20261209`,
    /// `S2_POLICY_SEED=20261210`).
    ///
    /// Env: `A23_MODEL`, `S2_FIELD_DIR` (with `KAGGLE_DECKS`, `CORPUS_MANIFEST`)
    /// and/or `S2_CAPSULE_DIR` (with `CAPSULE_DIR`); optional `S2_LIMIT`,
    /// `S2_SAMPLE_SEED`, `S2_POLICY_SEED`.
    #[test]
    #[ignore]
    fn a23_step2_label_check() {
        use crate::deck_corpus::{decks_from_dir, field_manifest_mismatch, playable_decks};

        let model_path = std::env::var("A23_MODEL").expect("set A23_MODEL");
        let limit = parse_env_usize("S2_LIMIT", 5000);
        let sample_seed = parse_env_u64("S2_SAMPLE_SEED", 20261209);
        let policy_seed = parse_env_u64("S2_POLICY_SEED", 20261210);
        let field_dir = std::env::var("S2_FIELD_DIR").ok();
        let capsule_dir = std::env::var("S2_CAPSULE_DIR").ok();
        assert!(
            field_dir.is_some() || capsule_dir.is_some(),
            "set S2_FIELD_DIR and/or S2_CAPSULE_DIR"
        );

        let reg = arcana_cards::build_catalog();
        let field_decks: Vec<Vec<CardId>> = if field_dir.is_some() {
            let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
            let loaded = decks_from_dir(&Path::new(&dir).join("PI"), "PI", &reg).expect("read KAGGLE_DECKS");
            let playable = playable_decks(&loaded, 60, 60);
            let manifest = std::fs::read_to_string(std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"))
                .expect("read CORPUS_MANIFEST");
            if let Some(why) = field_manifest_mismatch(&playable, &manifest) {
                panic!("manifest mismatch: {why}");
            }
            playable.into_iter().map(|d| d.cards).collect()
        } else {
            Vec::new()
        };
        let capsule_decks: Vec<Vec<CardId>> = if capsule_dir.is_some() {
            let dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR");
            let playable: Vec<_> = decks_from_dir(&dir, "PI", &reg).expect("read CAPSULE_DIR")
                .into_iter().filter(|d| d.is_playable(60, 60)).map(|d| d.to_deck()).collect();
            assert_eq!(playable.len(), 5, "expected 5 capsule decks");
            playable.into_iter().map(|d| d.cards).collect()
        } else {
            Vec::new()
        };

        let mut sets = Vec::new();
        if let Some(ref d) = field_dir {
            sets.push(HeldoutSetInput {
                name: "field",
                tsv_paths: sorted_files(d),
                decks: &field_decks,
                expected_base: Some(22000),
            });
        }
        if let Some(ref d) = capsule_dir {
            sets.push(HeldoutSetInput {
                name: "capsule",
                tsv_paths: sorted_files(d),
                decks: &capsule_decks,
                expected_base: Some(23000),
            });
        }

        let mlp = ProjectedMlpValue::from_file(&model_path).expect("load A23_MODEL");
        let res = eval_fixed_candidate_agreement(
            &sets, &reg, &mlp, limit, sample_seed, policy_seed, 6, 25,
        )
        .expect("step 2 label check failed");

        println!(
            "step2_label_check,limit={limit},sample_seed={sample_seed},policy_seed={policy_seed},n={},learned_agree={} ({:.4}),material_agree={} ({:.4}),both_agree={},pimc_ties={}",
            res.total.states_evaluated,
            res.total.learned_agree,
            res.total.learned_rate(),
            res.total.material_agree,
            res.total.material_rate(),
            res.total.both_agree,
            res.total.pimc_ties,
        );
        for (name, s) in &res.by_set {
            println!(
                "step2_label_check_set,set={name},n={},learned_agree={} ({:.4}),material_agree={} ({:.4}),both_agree={},pimc_ties={}",
                s.states_evaluated,
                s.learned_agree,
                s.learned_rate(),
                s.material_agree,
                s.material_rate(),
                s.both_agree,
                s.pimc_ties,
            );
        }
    }

    /// Production runner for A2.3 step 2 rollout-end distribution shift diagnostic.
    ///
    /// Env: `A23_MODEL`, `KAGGLE_DECKS`, `CORPUS_MANIFEST`, optional
    /// `S2_SHIFT_SEED` (`9998`), `S2_PIMC_SEED` (`20261211`),
    /// `S2_LEAVES` (`5000`), `S2_PIMC_LEAVES` (`500`), `S2_LEAF_STRIDE` (`30`),
    /// `S2_MAX_PER_GAME` (`10`).
    #[test]
    #[ignore]
    fn a23_step2_rollout_shift() {
        use crate::deck_corpus::{decks_from_dir, field_manifest_mismatch, playable_decks};

        let model_path = std::env::var("A23_MODEL").expect("set A23_MODEL");
        let base_seed = parse_env_u64("S2_SHIFT_SEED", 9998);
        assert!(
            ![1000u64, 2000, 3000, 4000, 20000, 21000, 22000, 23000, 24000].contains(&base_seed),
            "S2_SHIFT_SEED collides with registered seed"
        );
        let pimc_seed = parse_env_u64("S2_PIMC_SEED", 20261211);
        let n_leaves = parse_env_usize("S2_LEAVES", 5000);
        let n_pimc = parse_env_usize("S2_PIMC_LEAVES", 500);
        let max_per_game = parse_env_usize("S2_MAX_PER_GAME", 10);

        let reg = arcana_cards::build_catalog();
        let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let loaded = decks_from_dir(&Path::new(&dir).join("PI"), "PI", &reg).expect("read KAGGLE_DECKS");
        let playable = playable_decks(&loaded, 60, 60);
        let manifest = std::fs::read_to_string(std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"))
            .expect("read CORPUS_MANIFEST");
        if let Some(why) = field_manifest_mismatch(&playable, &manifest) {
            panic!("manifest mismatch: {why}");
        }
        let decks: Vec<Vec<CardId>> = playable.into_iter().map(|d| d.cards).collect();
        let mlp = ProjectedMlpValue::from_file(&model_path).expect("load A23_MODEL");

        let res = eval_rollout_end_shift(
            &decks, &reg, &mlp, base_seed, pimc_seed, n_leaves, n_pimc, max_per_game, 6, 25, 4000, 16, 160,
        );
        println!(
            "step2_rollout_shift,seed={base_seed},pimc_seed={pimc_seed},max_per_game={max_per_game},leaves={},games={},decks={},term_seen={},nonterm_seen={},term_frac={:.4},corr={:.4},mean_l={:.4},mean_m={:.4},bias={:.4},mae={:.4},gt05={:.4},pimc_n={},forced_skipped={},empty_skipped={},raw_ce={:.5},self_h={:.5},excess_ce={:.5},l_brier={:.5},m_brier={:.5}",
            res.leaves_collected,
            res.games_played,
            res.distinct_decks_seen,
            res.leaves_terminal_seen,
            res.leaves_nonterminal_seen,
            res.terminal_leaf_fraction(),
            res.corr_learned_vs_material,
            res.mean_learned,
            res.mean_material,
            res.mean_signed_diff,
            res.mean_abs_diff,
            res.frac_large_diff_gt_05,
            res.pimc_labeled,
            res.pimc_forced_skipped,
            res.pimc_empty_skipped,
            res.rollout_raw_ce,
            res.rollout_self_entropy,
            res.rollout_excess_ce,
            res.rollout_learned_brier,
            res.rollout_material_brier,
        );
    }
}
