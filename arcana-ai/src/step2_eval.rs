//! A2.3 step 2 (descriptive): fixed-candidate top-1 label agreement and
//! rollout-end distribution shift diagnostic.
//!
//! Implements the two descriptive checks registered in
//! `Arcana A2.3 pre-registration (2026-12-08)`:
//!
//! 1. [`eval_fixed_candidate_agreement`] — uniformly samples up to `N`
//!    held-out labeled states (`seed = 20261209`), replays each game from its
//!    seed and recorded action indices, reconstructs PIMC's exact deterministic
//!    candidate list via [`crate::search::pimc_candidate_subset`], verifies
//!    1-to-1 tag alignment against the `lab` row (`i` / `p<n>`), and scores
//!    that exact candidate list with [`crate::search::ValueMcPolicy::score_fixed_candidates`]
//!    (`6/25/10`, sampled-state mode) for both `vmc-learned` and `vmc-material`.
//!    Top-1 is the first strict maximum in list order, matching `StatePolicy::choose`.
//!
//! 2. [`eval_rollout_end_shift`] — collects non-terminal rollout-end leaf
//!    states reached by `heuristic_pick` inside sampled-state `vmc-material`
//!    games at an unused seed (`9998`), compares [`ProjectedMlpValue`] against
//!    [`MaterialValue`] on all leaves, and labels a fixed slice (500 leaves)
//!    with PIMC 16/160 (`seed = 20261211`) from `decider`'s perspective to
//!    measure rollout-end excess CE (`D_KL`) and Brier score directly.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::rc::Rc;

use arcana_core::engine::{new_game, step, EngineYield};
use arcana_core::legal_actions::legal_actions;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, PlayerId};
use rand::seq::SliceRandom;
use rand::SeedableRng;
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
    key: String,
    seats: [usize; 2],
    engine_seed: u64,
    acts: Vec<usize>,
    labs: Vec<LabRow>,
}

/// Output of [`eval_fixed_candidate_agreement`].
#[derive(Clone, Debug)]
pub struct LabelCheckSummary {
    pub states_evaluated: usize,
    pub learned_agree: usize,
    pub material_agree: usize,
    pub both_agree: usize,
    pub pimc_ties: usize,
}

impl LabelCheckSummary {
    pub fn learned_rate(&self) -> f64 {
        self.learned_agree as f64 / self.states_evaluated.max(1) as f64
    }
    pub fn material_rate(&self) -> f64 {
        self.material_agree as f64 / self.states_evaluated.max(1) as f64
    }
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

fn parse_tsv_games(tsv_paths: &[impl AsRef<Path>], n_decks: usize) -> Result<Vec<CorpusGame>, String> {
    let mut out = Vec::new();
    for path in tsv_paths {
        let path = path.as_ref();
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let mut pending_meta: HashMap<String, ([usize; 2], u64)> = HashMap::new();
        let mut pending_labs: HashMap<String, Vec<LabRow>> = HashMap::new();

        for (lineno, line) in BufReader::new(file).lines().enumerate() {
            let line = line.map_err(|e| format!("{}:{}: {e}", path.display(), lineno + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "game" => {
                    if f.len() < 5 {
                        return Err(format!("{}:{}: malformed game row", path.display(), lineno + 1));
                    }
                    let s0: usize = f[2].parse().map_err(|_| format!("{}:{}: bad seat0", path.display(), lineno + 1))?;
                    let s1: usize = f[3].parse().map_err(|_| format!("{}:{}: bad seat1", path.display(), lineno + 1))?;
                    let seed: u64 = f[4].parse().map_err(|_| format!("{}:{}: bad seed", path.display(), lineno + 1))?;
                    if s0 >= n_decks || s1 >= n_decks {
                        return Err(format!("{}:{}: deck index out of bounds", path.display(), lineno + 1));
                    }
                    pending_meta.insert(f[1].to_string(), ([s0, s1], seed));
                }
                "lab" => {
                    if f.len() < 9 {
                        return Err(format!("{}:{}: malformed lab row", path.display(), lineno + 1));
                    }
                    let decision_idx: usize = f[2].parse().map_err(|_| format!("{}:{}: bad decision", path.display(), lineno + 1))?;
                    let player: PlayerId = f[3].parse().map_err(|_| format!("{}:{}: bad player", path.display(), lineno + 1))?;
                    let turn: u32 = f[4].parse().map_err(|_| format!("{}:{}: bad turn", path.display(), lineno + 1))?;
                    let legal_len: usize = f[5].parse().map_err(|_| format!("{}:{}: bad legal_len", path.display(), lineno + 1))?;
                    let mut cands = Vec::new();
                    for tok in f[8].split(';').filter(|s| !s.is_empty()) {
                        let (tag, sc) = tok
                            .split_once(':')
                            .ok_or_else(|| format!("{}:{}: bad candidate token {tok:?}", path.display(), lineno + 1))?;
                        let score: f32 = sc
                            .parse()
                            .map_err(|_| format!("{}:{}: bad candidate score {sc:?}", path.display(), lineno + 1))?;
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
                    let (seats, engine_seed) = pending_meta
                        .remove(&key)
                        .ok_or_else(|| format!("{}:{}: end for unknown game {key}", path.display(), lineno + 1))?;
                    let acts: Vec<usize> = if f[6].is_empty() {
                        Vec::new()
                    } else {
                        f[6].split(',')
                            .map(|x| x.parse::<usize>().map_err(|_| format!("{}:{}: bad action {x:?}", path.display(), lineno + 1)))
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    let labs = pending_labs.remove(&key).unwrap_or_default();
                    out.push(CorpusGame { key, seats, engine_seed, acts, labs });
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

/// Evaluate fixed-candidate top-1 agreement of `mlp` (`vmc-learned`) and
/// `MaterialValue` (`vmc-material`) against PIMC 16/160's recorded `lab` rows
/// on up to `sample_limit` uniformly sampled held-out states.
#[allow(clippy::too_many_arguments)]
pub fn eval_fixed_candidate_agreement(
    tsv_paths: &[impl AsRef<Path>],
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    mlp: &ProjectedMlpValue,
    sample_limit: usize,
    sample_seed: u64,
    policy_seed: u64,
    vmc_rollouts: u32,
    vmc_depth: u32,
) -> Result<LabelCheckSummary, String> {
    let games = parse_tsv_games(tsv_paths, decks.len())?;

    // Enumerate all (game_idx, lab_idx) pairs and sample uniformly without replacement.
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

    let mut summary = LabelCheckSummary {
        states_evaluated: 0,
        learned_agree: 0,
        material_agree: 0,
        both_agree: 0,
        pimc_ties: 0,
    };

    for gi in game_ids {
        let g = &games[gi];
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
                if pimc_scores.iter().filter(|&&s| s == max_val).count() > 1 {
                    summary.pimc_ties += 1;
                }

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
                summary.states_evaluated += 1;
                if l_ok {
                    summary.learned_agree += 1;
                }
                if m_ok {
                    summary.material_agree += 1;
                }
                if l_ok && m_ok {
                    summary.both_agree += 1;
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

    Ok(summary)
}

/// Exact player to act at a non-terminal [`GameState`] (matching
/// `arcana_core::legal_actions`).
fn mover_of(state: &GameState) -> PlayerId {
    if let Some(ref c) = state.pending_choice {
        c.choosing_player
    } else {
        state.priority_player()
    }
}

/// Output of [`eval_rollout_end_shift`].
#[derive(Clone, Debug)]
pub struct RolloutShiftSummary {
    pub leaves_collected: usize,
    pub games_played: usize,
    pub corr_learned_vs_material: f64,
    pub mean_learned: f64,
    pub mean_material: f64,
    pub mean_signed_diff: f64,
    pub mean_abs_diff: f64,
    pub frac_large_diff_gt_05: f64,
    pub pimc_labeled: usize,
    pub pimc_skipped: usize,
    pub rollout_raw_ce: f64,
    pub rollout_self_entropy: f64,
    pub rollout_excess_ce: f64,
    pub rollout_learned_brier: f64,
    pub rollout_material_brier: f64,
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

/// Collect `n_leaves` non-terminal rollout-end leaf states from sampled-state
/// `vmc-material` games at `base_seed`, compare `mlp` against `MaterialValue`,
/// and label the first `n_pimc_label` leaves with PIMC (`pimc_samples`/`pimc_cap`).
#[allow(clippy::too_many_arguments)]
pub fn eval_rollout_end_shift(
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    mlp: &ProjectedMlpValue,
    base_seed: u64,
    pimc_seed: u64,
    n_leaves: usize,
    n_pimc_label: usize,
    leaf_stride: usize,
    pimc_samples: u32,
    pimc_cap: u32,
) -> RolloutShiftSummary {
    struct LeafSample {
        state: GameState,
        decider: PlayerId,
        seat_decks: Vec<DeckList>,
    }

    struct RecordingMaterial {
        leaves: Rc<RefCell<Vec<LeafSample>>>,
        seat_decks: Vec<DeckList>,
        limit: usize,
        stride: usize,
        seen: Cell<usize>,
    }

    impl ValueFn for RecordingMaterial {
        fn value(&self, state: &GameState, player: PlayerId) -> f32 {
            let v = MaterialValue.value(state, player);
            if state.result.is_none() {
                let c = self.seen.get();
                self.seen.set(c + 1);
                if c % self.stride == 0 && self.leaves.borrow().len() < self.limit {
                    self.leaves.borrow_mut().push(LeafSample {
                        state: state.clone(),
                        decider: player,
                        seat_decks: self.seat_decks.clone(),
                    });
                }
            }
            v
        }
    }

    let stride = leaf_stride.max(1);
    let leaves: Rc<RefCell<Vec<LeafSample>>> = Rc::new(RefCell::new(Vec::with_capacity(n_leaves)));
    let pairs = if decks.len() >= 2 {
        gauntlet_pairs(decks.len())
    } else {
        vec![(0, 0)]
    };

    let mut games_played = 0usize;
    let mut cursor = 0usize;
    while leaves.borrow().len() < n_leaves {
        let (i, j) = pairs[cursor % pairs.len()];
        let rep = (cursor / pairs.len()) as u64;
        let engine_seed = mix4(base_seed, i as u64, j as u64, rep);
        let seat_decks = if rep % 2 == 0 {
            vec![decks[i].clone(), decks[j].clone()]
        } else {
            vec![decks[j].clone(), decks[i].clone()]
        };

        let make_pol = |seed: u64| -> Box<dyn StatePolicy> {
            let rec = RecordingMaterial {
                leaves: Rc::clone(&leaves),
                seat_decks: seat_decks.clone(),
                limit: n_leaves,
                stride,
                seen: Cell::new(0),
            };
            Box::new(ValueMcPolicy::sampled_with_budget(
                Box::new(rec),
                seed,
                6,
                25,
                10,
                seat_decks.clone(),
            ))
        };
        let mut p0 = make_pol(engine_seed ^ 0xA5A5_A5A5_A5A5_A5A5);
        let mut p1 = make_pol(engine_seed ^ 0x5A5A_5A5A_5A5A_5A5A);
        let mut slots: Vec<&mut dyn StatePolicy> = vec![p0.as_mut(), p1.as_mut()];
        let _ = play_match(seat_decks, registry, engine_seed, &mut slots, 2000);
        games_played += 1;
        cursor += 1;
        // Safety bound against degenerate zero-leaf games.
        if games_played > n_leaves.max(10) * 5 {
            break;
        }
    }

    let collected = leaves.borrow();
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

    // Label up to `n_pimc_label` rollout-end leaves with PIMC from `decider`'s perspective.
    let mut pimc_labeled = 0usize;
    let mut pimc_skipped = 0usize;
    let mut raw_ce_sum = 0.0;
    let mut self_h_sum = 0.0;
    let mut l_brier_sum = 0.0;
    let mut m_brier_sum = 0.0;

    for (idx, sample) in collected.iter().enumerate() {
        if pimc_labeled >= n_pimc_label {
            break;
        }
        if sample.state.result.is_some() {
            pimc_skipped += 1;
            continue;
        }
        let legal = legal_actions(&sample.state, registry);
        if legal.is_empty() {
            pimc_skipped += 1;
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
        let best_v = if best_v.is_finite() {
            best_v.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let y = if mover == sample.decider {
            ((best_v as f64) + 1.0) / 2.0
        } else {
            (1.0 - (best_v as f64)) / 2.0
        }
        .clamp(0.0, 1.0);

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
        corr_learned_vs_material: pearson_r(&l_vals, &m_vals),
        mean_learned: mean_l,
        mean_material: mean_m,
        mean_signed_diff: mean_l - mean_m,
        mean_abs_diff: abs_sum / nl,
        frac_large_diff_gt_05: large_cnt as f64 / nl,
        pimc_labeled,
        pimc_skipped,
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

    /// Build a real 2-game synthetic corpus TSV using genuine `PimcPolicy::score_actions`
    /// (tiny budget 2/10/10) so the `lab` rows carry genuine `i:score` / `p<n>:score` tags.
    fn write_real_pimc_tsv(reg: &CardRegistry, decks: &[Vec<CardId>], path: &Path) {
        let mut f = File::create(path).unwrap();
        writeln!(f, "cfg\tcorpus\tfield\tbase 9999\treps 0..2").unwrap();
        for rep in 0..2u64 {
            let seed = 95_000 + rep;
            let key = format!("field:0:{rep}");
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
    fn fixed_candidate_label_check_verifies_tags_and_computes_agreement() {
        let reg = arcana_cards::build_catalog();
        let deck = arcana_cards::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];

        let tmp = std::env::temp_dir().join(format!("arcana_step2_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tsv = tmp.join("heldout.tsv");
        write_real_pimc_tsv(&reg, &decks, &tsv);

        let mlp = ProjectedMlpValue::random_dummy(32, Activation::Relu, 11);
        let res = eval_fixed_candidate_agreement(
            &[&tsv],
            &decks,
            &reg,
            &mlp,
            6,
            20261209,
            20261210,
            2,
            10,
        )
        .expect("step 2 label check should succeed");
        assert!(res.states_evaluated >= 4, "got {} states", res.states_evaluated);
        assert!(res.learned_agree <= res.states_evaluated);
        assert!(res.material_agree <= res.states_evaluated);
        assert!(res.both_agree <= res.learned_agree.min(res.material_agree));

        // Corrupt a candidate tag in the TSV and confirm alignment check catches it.
        let bad_tsv = tmp.join("bad.tsv");
        let text = std::fs::read_to_string(&tsv).unwrap();
        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        for l in &mut lines {
            if l.starts_with("lab\t") {
                let mut f: Vec<String> = l.split('\t').map(|s| s.to_string()).collect();
                f[8] = f[8].replacen(':', ":0.0;p99:", 1); // wrong count/tag
                *l = f.join("\t");
            }
        }
        std::fs::write(&bad_tsv, lines.join("\n")).unwrap();
        assert!(eval_fixed_candidate_agreement(&[&bad_tsv], &decks, &reg, &mlp, 6, 20261209, 20261210, 2, 10).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rollout_end_shift_collects_and_labels_nonterminal_leaves() {
        let reg = arcana_cards::build_catalog();
        let deck = arcana_cards::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];
        let mlp = ProjectedMlpValue::random_dummy(32, Activation::Relu, 13);

        let res = eval_rollout_end_shift(
            &decks, &reg, &mlp, 9998, 20261211, 12, 4, 5, 2, 10,
        );
        assert_eq!(res.leaves_collected, 12);
        assert_eq!(res.pimc_labeled, 4);
        assert!(res.corr_learned_vs_material.is_finite());
        assert!(res.rollout_excess_ce >= -1e-6, "KL must be non-negative: {}", res.rollout_excess_ce);
        assert!((0.0..=1.0).contains(&res.rollout_learned_brier));
        assert!((0.0..=1.0).contains(&res.rollout_material_brier));
    }

    /// Production runner for A2.3 step 2 fixed-candidate top-1 agreement.
    ///
    /// Env: `A23_MODEL`, `S2_IN_DIR`, `S2_SET` (`field` or `capsule`),
    /// `KAGGLE_DECKS` + `CORPUS_MANIFEST` (field) or `CAPSULE_DIR` (capsule),
    /// optional `S2_LIMIT` (default `5000`), `S2_SAMPLE_SEED` (`20261209`),
    /// `S2_POLICY_SEED` (`20261210`).
    #[test]
    #[ignore]
    fn a23_step2_label_check() {
        use crate::deck_corpus::{decks_from_dir, field_manifest_mismatch, playable_decks};

        let model_path = std::env::var("A23_MODEL").expect("set A23_MODEL");
        let in_dir = std::env::var("S2_IN_DIR").expect("set S2_IN_DIR");
        let set = std::env::var("S2_SET").unwrap_or_else(|_| "field".into());
        let limit: usize = std::env::var("S2_LIMIT").ok().and_then(|s| s.parse().ok()).unwrap_or(5000);
        let sample_seed: u64 = std::env::var("S2_SAMPLE_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(20261209);
        let policy_seed: u64 = std::env::var("S2_POLICY_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(20261210);

        let reg = arcana_cards::build_catalog();
        let decks: Vec<Vec<CardId>> = match set.as_str() {
            "field" => {
                let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
                let loaded = decks_from_dir(&Path::new(&dir).join("PI"), "PI", &reg).expect("read KAGGLE_DECKS");
                let playable = playable_decks(&loaded, 60, 60);
                let manifest = std::fs::read_to_string(std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"))
                    .expect("read CORPUS_MANIFEST");
                if let Some(why) = field_manifest_mismatch(&playable, &manifest) {
                    panic!("manifest mismatch: {why}");
                }
                playable.into_iter().map(|d| d.cards).collect()
            }
            "capsule" => {
                let dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR");
                let playable: Vec<_> = decks_from_dir(&dir, "PI", &reg).expect("read CAPSULE_DIR")
                    .into_iter().filter(|d| d.is_playable(60, 60)).map(|d| d.to_deck()).collect();
                assert_eq!(playable.len(), 5);
                playable.into_iter().map(|d| d.cards).collect()
            }
            other => panic!("S2_SET {other}: expected field or capsule"),
        };
        let mut files: Vec<_> = std::fs::read_dir(&in_dir)
            .expect("read S2_IN_DIR")
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        let mlp = ProjectedMlpValue::from_file(&model_path).expect("load A23_MODEL");

        let res = eval_fixed_candidate_agreement(
            &files, &decks, &reg, &mlp, limit, sample_seed, policy_seed, 6, 25,
        )
        .expect("step 2 label check failed");
        println!(
            "step2_label_check,set={set},n={},learned_agree={} ({:.4}),material_agree={} ({:.4}),both_agree={},pimc_ties={}",
            res.states_evaluated,
            res.learned_agree,
            res.learned_rate(),
            res.material_agree,
            res.material_rate(),
            res.both_agree,
            res.pimc_ties
        );
    }

    /// Production runner for A2.3 step 2 rollout-end distribution shift diagnostic.
    ///
    /// Env: `A23_MODEL`, `KAGGLE_DECKS`, `CORPUS_MANIFEST`, optional
    /// `S2_SHIFT_SEED` (`9998`), `S2_PIMC_SEED` (`20261211`),
    /// `S2_LEAVES` (`5000`), `S2_PIMC_LEAVES` (`500`), `S2_LEAF_STRIDE` (`30`).
    #[test]
    #[ignore]
    fn a23_step2_rollout_shift() {
        use crate::deck_corpus::{decks_from_dir, field_manifest_mismatch, playable_decks};

        let model_path = std::env::var("A23_MODEL").expect("set A23_MODEL");
        let base_seed: u64 = std::env::var("S2_SHIFT_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(9998);
        assert!(
            ![1000u64, 2000, 3000, 4000, 20000, 21000, 22000, 23000, 24000].contains(&base_seed),
            "S2_SHIFT_SEED collides with registered seed"
        );
        let pimc_seed: u64 = std::env::var("S2_PIMC_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(20261211);
        let n_leaves: usize = std::env::var("S2_LEAVES").ok().and_then(|s| s.parse().ok()).unwrap_or(5000);
        let n_pimc: usize = std::env::var("S2_PIMC_LEAVES").ok().and_then(|s| s.parse().ok()).unwrap_or(500);
        let stride: usize = std::env::var("S2_LEAF_STRIDE").ok().and_then(|s| s.parse().ok()).unwrap_or(30);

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

        let res = eval_rollout_end_shift(&decks, &reg, &mlp, base_seed, pimc_seed, n_leaves, n_pimc, stride, 16, 160);
        println!(
            "step2_rollout_shift,leaves={},games={},corr={:.4},mean_l={:.4},mean_m={:.4},bias={:.4},mae={:.4},gt05={:.4},pimc_n={},skipped={},raw_ce={:.5},self_h={:.5},excess_ce={:.5},l_brier={:.5},m_brier={:.5}",
            res.leaves_collected,
            res.games_played,
            res.corr_learned_vs_material,
            res.mean_learned,
            res.mean_material,
            res.mean_signed_diff,
            res.mean_abs_diff,
            res.frac_large_diff_gt_05,
            res.pimc_labeled,
            res.pimc_skipped,
            res.rollout_raw_ce,
            res.rollout_self_entropy,
            res.rollout_excess_ce,
            res.rollout_learned_brier,
            res.rollout_material_brier,
        );
    }
}
