// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! RL P3: a value function LEARNED from self-play, the first rung past the
//! hand-tuned [`crate::search::MaterialValue`] heuristic.
//!
//! Pipeline (pure Rust, no external ML stack):
//! 1. [`collect_value_data`] plays self-play games and labels each visited
//!    state, from BOTH players' perspectives, with that player's eventual game
//!    outcome (win=1 / draw=0.5 / loss=0) — Monte-Carlo value targets.
//! 2. Features come from [`BasicE2Encoder`] (123 perspective-relative floats);
//!    they are standardized (zero mean / unit variance per feature) so plain
//!    gradient descent converges.
//! 3. [`train_logistic`] fits logistic regression (win probability) by
//!    full-batch gradient descent with L2.
//! 4. [`LinearValue`] wraps the weights as a [`ValueFn`]: it re-encodes +
//!    standardizes a state and returns `2·σ(w·x+b) − 1` in [-1, 1] (with the
//!    terminal result overriding to ±1), so it drops into any value-based
//!    policy ([`crate::search::GreedyValuePolicy`]).
//!
//! The payoff is measured by the yardstick: greedy(learned) vs greedy(material)
//! vs random vs PIMC in a round-robin.

use arcana_core::engine::{new_game, step, EngineYield};
use arcana_core::registry::CardRegistry;
use arcana_core::state::{GameResult, GameState};
use arcana_core::types::{CardId, PlayerId};

use crate::information_set::project;
use crate::mlp::{
    read_f32_vec_le, read_u32_le, write_f32_slice_le, write_u32_le, AWGT_KIND_LINEAR, AWGT_MAGIC,
    AWGT_VERSION, AWGT_VERSION_V2,
};
use crate::observation::{
    BasicE2Encoder, CreaturePtMode, Encoder, LeafEncoderKind, BASIC_E3_DIM_TWO_PLAYERS,
};
use crate::search::{PimcPolicy, RandomStatePolicy, StatePolicy, ValueFn};

fn sigmoid(z: f32) -> f32 {
    1.0 / (1.0 + crate::portable::exp(-z))
}

/// Play `n_games` self-play games (both seats built by `make_policy`, seeded per
/// game) on the mirror `deck`, returning `(features, labels)`: at every decision
/// state, one row PER PLAYER — `encoder.encode(state, Some(p))` with label 1.0
/// if `p` won the game, 0.5 on a draw, 0.0 on a loss. Recording both
/// perspectives (not just the mover's) covers the "opponent to move" states a
/// greedy policy evaluates at inference time.
pub fn collect_value_data(
    deck: &[CardId],
    registry: &CardRegistry,
    n_games: u32,
    max_steps: u32,
    make_policy: &dyn Fn(u64) -> Box<dyn StatePolicy>,
    encoder: &dyn Encoder,
    seed: u64,
) -> (Vec<Vec<f32>>, Vec<f32>) {
    let mut x: Vec<Vec<f32>> = Vec::new();
    let mut y: Vec<f32> = Vec::new();

    for g in 0..n_games {
        let mut pa = make_policy(seed.wrapping_add(g as u64 * 2 + 1));
        let mut pb = make_policy(seed.wrapping_add(g as u64 * 2 + 2));
        let decks = vec![deck.to_vec(), deck.to_vec()];
        let (mut state, mut yld) = new_game(decks, registry, seed.wrapping_add(g as u64));

        // (row index in x, perspective) pending a label once the game ends.
        let mut pending: Vec<(usize, PlayerId)> = Vec::new();
        let mut steps = 0u32;
        let result = loop {
            match yld {
                EngineYield::GameOver(r) => break r,
                EngineYield::PendingDecision { player, legal_actions, .. } => {
                    if steps >= max_steps || legal_actions.is_empty() {
                        break GameResult::Draw;
                    }
                    for p in 0..state.num_players() {
                        let row = x.len();
                        x.push(encoder.encode(&state, Some(p)));
                        y.push(0.0); // filled in below
                        pending.push((row, p));
                    }
                    let action = if player == 0 {
                        pa.choose(&state, registry, player, &legal_actions)
                    } else {
                        pb.choose(&state, registry, player, &legal_actions)
                    };
                    let (s, yy) = step(state, action, registry);
                    state = s; yld = yy; steps += 1;
                }
            }
        };

        for (row, p) in pending {
            y[row] = match result {
                GameResult::Win(w) => if w == p { 1.0 } else { 0.0 },
                GameResult::Eliminated(e) => if e == p { 0.0 } else { 1.0 },
                GameResult::Draw => 0.5,
            };
        }
    }
    (x, y)
}

/// Standardize `x` IN PLACE to zero mean / unit variance per column; returns
/// `(means, stds)` (std clamped to ≥ 1e-6 so constant features don't divide by
/// zero). The same transform must be applied at inference — [`LinearValue`]
/// stores them.
pub fn standardize(x: &mut [Vec<f32>]) -> (Vec<f32>, Vec<f32>) {
    let d = x.first().map(|r| r.len()).unwrap_or(0);
    let n = x.len().max(1) as f32;
    let mut means = vec![0.0f32; d];
    for row in x.iter() {
        for j in 0..d { means[j] += row[j]; }
    }
    for m in means.iter_mut() { *m /= n; }
    let mut stds = vec![0.0f32; d];
    for row in x.iter() {
        for j in 0..d { let dlt = row[j] - means[j]; stds[j] += dlt * dlt; }
    }
    for s in stds.iter_mut() { *s = (*s / n).sqrt().max(1e-6); }
    for row in x.iter_mut() {
        for j in 0..d { row[j] = (row[j] - means[j]) / stds[j]; }
    }
    (means, stds)
}

/// Logistic regression by full-batch gradient descent with L2 regularization.
/// `x` is assumed already standardized. Returns `(weights, bias)`.
pub fn train_logistic(
    x: &[Vec<f32>], y: &[f32], epochs: usize, lr: f32, l2: f32,
) -> (Vec<f32>, f32) {
    let n = x.len();
    assert!(n > 0 && n == y.len(), "need matching non-empty x/y");
    let d = x[0].len();
    let mut w = vec![0.0f32; d];
    let mut b = 0.0f32;
    let scale = lr / n as f32;
    for _ in 0..epochs {
        let mut gw = vec![0.0f32; d];
        let mut gb = 0.0f32;
        for (xi, &yi) in x.iter().zip(y) {
            let p = sigmoid(b + dot(&w, xi));
            let err = p - yi;
            for j in 0..d { gw[j] += err * xi[j]; }
            gb += err;
        }
        for j in 0..d { w[j] -= scale * gw[j] + lr * l2 * w[j]; }
        b -= scale * gb;
    }
    (w, b)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A self-play-learned value function: logistic regression over
/// [`BasicE2Encoder`] features. Implements [`ValueFn`] so it drops into
/// [`crate::search::GreedyValuePolicy`] (or any value-based policy). `Clone` so
/// one trained model can seed a fresh policy per game in a tournament.
#[derive(Clone)]
pub struct LinearValue<E: Encoder + Clone = BasicE2Encoder> {
    encoder: E,
    means: Vec<f32>,
    stds: Vec<f32>,
    weights: Vec<f32>,
    bias: f32,
}

impl<E: Encoder + Clone> LinearValue<E> {
    /// Win probability for `player` in `[0, 1]` (no terminal override).
    pub fn win_prob(&self, state: &GameState, player: PlayerId) -> f32 {
        let f = self.encoder.encode(state, Some(player));
        let mut z = self.bias;
        for j in 0..f.len() {
            z += (f[j] - self.means[j]) / self.stds[j] * self.weights[j];
        }
        sigmoid(z)
    }
}

impl<E: Encoder + Clone> ValueFn for LinearValue<E> {
    fn value(&self, state: &GameState, player: PlayerId) -> f32 {
        match state.result {
            Some(GameResult::Win(p)) => if p == player { 1.0 } else { -1.0 },
            Some(GameResult::Draw) => 0.0,
            Some(GameResult::Eliminated(p)) => if p == player { -1.0 } else { 1.0 },
            None => 2.0 * self.win_prob(state, player) - 1.0,
        }
    }
}

/// Honest-information linear value leaf for A2.3: ALWAYS projects `state` to
/// `player`'s view ([`crate::information_set::project`]) before running
/// [`BasicE2Encoder`]. Uses the same `AWGT` v1 binary format as
/// [`crate::mlp::ProjectedMlpValue`].
#[derive(Clone, Debug)]
pub struct ProjectedLinearValue {
    encoder: LeafEncoderKind,
    means: Vec<f32>,
    stds: Vec<f32>,
    weights: Vec<f32>,
    bias: f32,
}

impl ProjectedLinearValue {
    pub fn new(means: Vec<f32>, stds: Vec<f32>, weights: Vec<f32>, bias: f32) -> Result<Self, String> {
        Self::new_with_encoder(means, stds, weights, bias, LeafEncoderKind::BasicE2Printed)
    }

    pub fn new_with_pt_mode(
        means: Vec<f32>,
        stds: Vec<f32>,
        weights: Vec<f32>,
        bias: f32,
        pt_mode: CreaturePtMode,
    ) -> Result<Self, String> {
        Self::new_with_encoder(means, stds, weights, bias, LeafEncoderKind::from(pt_mode))
    }

    pub fn new_with_encoder(
        means: Vec<f32>,
        stds: Vec<f32>,
        weights: Vec<f32>,
        bias: f32,
        encoder: LeafEncoderKind,
    ) -> Result<Self, String> {
        let d = encoder.dim();
        if means.len() != d || stds.len() != d || weights.len() != d {
            return Err(format!(
                "expected length {d} for {:?}, got means={} stds={} weights={}",
                encoder, means.len(), stds.len(), weights.len()
            ));
        }
        if means.iter().chain(&stds).chain(&weights).any(|v| !v.is_finite()) || !bias.is_finite() {
            return Err("linear parameters contain non-finite values".to_string());
        }
        if let Some((j, &s)) = stds.iter().enumerate().find(|(_, &s)| s <= 0.0) {
            return Err(format!("stds[{j}] must be > 0, got {s}"));
        }
        Ok(Self {
            encoder,
            means,
            stds,
            weights,
            bias,
        })
    }

    pub fn encoder_kind(&self) -> LeafEncoderKind {
        self.encoder
    }

    pub fn pt_mode(&self) -> CreaturePtMode {
        self.encoder.pt_mode()
    }

    pub fn win_prob(&self, state: &GameState, player: PlayerId) -> f32 {
        let obs = project(state, player);
        let d = self.encoder.dim();
        let mut buf = [0.0f32; BASIC_E3_DIM_TWO_PLAYERS];
        self.encoder.encode_two_players_into(&obs.state, Some(player), &mut buf[..d]);
        self.win_prob_from_raw_features(&buf[..d])
    }

    /// Forward pass on an already-encoded (unstandardized) feature vector,
    /// for PyTorch↔Rust parity checks.
    pub fn win_prob_from_raw_features(&self, features: &[f32]) -> f32 {
        let d = self.encoder.dim();
        assert_eq!(features.len(), d, "feature dim mismatch");
        let mut z = self.bias;
        for j in 0..d {
            z += (features[j] - self.means[j]) / self.stds[j] * self.weights[j];
        }
        sigmoid(z)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        match self.encoder {
            LeafEncoderKind::BasicE2Printed => self.to_bytes_version(AWGT_VERSION),
            LeafEncoderKind::BasicE2Computed | LeafEncoderKind::BasicE3 => {
                self.to_bytes_version(AWGT_VERSION_V2)
            }
        }
    }

    pub fn to_bytes_v2(&self) -> Vec<u8> {
        self.to_bytes_version(AWGT_VERSION_V2)
    }

    fn to_bytes_version(&self, version: u32) -> Vec<u8> {
        let d = self.encoder.dim();
        let hdr_bytes = if version == AWGT_VERSION_V2 { 28 } else { 24 };
        let mut out = Vec::with_capacity(hdr_bytes + 4 * (3 * d + 1));
        out.extend_from_slice(AWGT_MAGIC);
        write_u32_le(&mut out, version);
        write_u32_le(&mut out, AWGT_KIND_LINEAR);
        write_u32_le(&mut out, 0); // activation = None
        write_u32_le(&mut out, d as u32);
        write_u32_le(&mut out, 0); // h = 0
        if version == AWGT_VERSION_V2 {
            write_u32_le(&mut out, self.encoder.to_code());
        }
        write_f32_slice_le(&mut out, &self.means);
        write_f32_slice_le(&mut out, &self.stds);
        write_f32_slice_le(&mut out, &self.weights);
        write_f32_slice_le(&mut out, &[self.bias]);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 24 || &bytes[0..4] != AWGT_MAGIC {
            return Err("not an AWGT weight file (bad magic)".to_string());
        }
        let mut off = 4;
        let ver = read_u32_le(bytes, &mut off)?;
        if ver != AWGT_VERSION && ver != AWGT_VERSION_V2 {
            return Err(format!("unsupported AWGT version {ver}"));
        }
        let kind = read_u32_le(bytes, &mut off)?;
        if kind != AWGT_KIND_LINEAR {
            return Err(format!("expected Linear kind ({AWGT_KIND_LINEAR}), got {kind}"));
        }
        let act = read_u32_le(bytes, &mut off)?;
        if act != 0 {
            return Err(format!("expected activation 0 for linear, got {act}"));
        }
        let d = read_u32_le(bytes, &mut off)? as usize;
        let h = read_u32_le(bytes, &mut off)? as usize;
        if h != 0 {
            return Err(format!("expected h=0 for linear, got {h}"));
        }
        let encoder = if ver == AWGT_VERSION_V2 {
            LeafEncoderKind::from_code(read_u32_le(bytes, &mut off)?)?
        } else {
            LeafEncoderKind::BasicE2Printed
        };
        if d != encoder.dim() {
            return Err(format!(
                "AWGT dim {d} does not match {:?} expected dim {}",
                encoder,
                encoder.dim()
            ));
        }
        let means = read_f32_vec_le(bytes, &mut off, d, "means")?;
        let stds = read_f32_vec_le(bytes, &mut off, d, "stds")?;
        let weights = read_f32_vec_le(bytes, &mut off, d, "weights")?;
        let bias = read_f32_vec_le(bytes, &mut off, 1, "bias")?[0];
        if off != bytes.len() {
            return Err(format!("trailing bytes in AWGT file: {} remaining", bytes.len() - off));
        }
        Self::new_with_encoder(means, stds, weights, bias, encoder)
    }

    pub fn to_file(&self, path: impl AsRef<std::path::Path>) -> Result<(), String> {
        std::fs::write(path, self.to_bytes()).map_err(|e| format!("write AWGT file: {e}"))
    }

    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("read AWGT file: {e}"))?;
        Self::from_bytes(&bytes)
    }
}

impl ValueFn for ProjectedLinearValue {
    fn value(&self, state: &GameState, player: PlayerId) -> f32 {
        match state.result {
            Some(GameResult::Win(p)) => if p == player { 1.0 } else { -1.0 },
            Some(GameResult::Draw) => 0.0,
            Some(GameResult::Eliminated(p)) => if p == player { -1.0 } else { 1.0 },
            None => 2.0 * self.win_prob(state, player) - 1.0,
        }
    }
}

/// End-to-end with the default identity-free [`BasicE2Encoder`] (123 features) —
/// the stable path. See [`learn_value_with_encoder`] to swap the encoder (e.g.
/// [`crate::observation::IdentityEncoder`] for the card-identity ablation).
#[allow(clippy::too_many_arguments)]
pub fn learn_value(
    deck: &[CardId],
    registry: &CardRegistry,
    n_games: u32,
    max_steps: u32,
    make_policy: &dyn Fn(u64) -> Box<dyn StatePolicy>,
    epochs: usize,
    lr: f32,
    l2: f32,
    seed: u64,
) -> LinearValue {
    learn_value_with_encoder(
        deck, registry, n_games, max_steps, make_policy, epochs, lr, l2, seed,
        BasicE2Encoder::for_two_players(),
    )
}

/// End-to-end over ANY [`Encoder`]: collect self-play data with `make_policy`,
/// standardize, fit logistic regression, and return the [`LinearValue`] that
/// re-encodes with the SAME `encoder` at inference. This is the representation
/// lever — pass an [`crate::observation::IdentityEncoder`] to give the learned
/// value card-identity features the 123-feature base cannot see.
#[allow(clippy::too_many_arguments)]
pub fn learn_value_with_encoder<E: Encoder + Clone>(
    deck: &[CardId],
    registry: &CardRegistry,
    n_games: u32,
    max_steps: u32,
    make_policy: &dyn Fn(u64) -> Box<dyn StatePolicy>,
    epochs: usize,
    lr: f32,
    l2: f32,
    seed: u64,
    encoder: E,
) -> LinearValue<E> {
    let (mut x, y) =
        collect_value_data(deck, registry, n_games, max_steps, make_policy, &encoder, seed);
    let (means, stds) = standardize(&mut x);
    let (weights, bias) = train_logistic(&x, &y, epochs, lr, l2);
    LinearValue { encoder, means, stds, weights, bias }
}

// =============================================================================
// Dense PIMC-value distillation (RL benchmark experiment 3)
// =============================================================================

/// Collect DENSE per-state value targets over a RANDOM self-play state
/// distribution (matching the terminal-outcome baseline's states), labeled by
/// PIMC instead of the eventual game outcome.
///
/// At a visited decision state the teacher `PimcPolicy` scores the actions for
/// the player to move; the best score `v ∈ [-1, 1]` is that mover's position
/// value (`crate::search::PimcPolicy::score_actions`). We emit one row per
/// perspective: the **mover** labeled `(v+1)/2`, the **opponent** the
/// complementary `(1-v)/2` — soft win-probability targets [`train_logistic`]
/// consumes directly. This is the dense signal the two prior nulls (distribution,
/// representation) pointed at: one high-information label per state instead of one
/// noisy terminal bit per game.
///
/// Sampling: every `stride`-th multi-action decision, up to `max_states/(2·games)`
/// states per game (so labels spread across games, not just game 0), capped at
/// `max_states` rows total. States come from RANDOM self-play seeded off `seed`,
/// so the distribution matches [`collect_value_data`] under a random maker.
#[allow(clippy::too_many_arguments)]
pub fn collect_pimc_value_data(
    deck: &[CardId],
    registry: &CardRegistry,
    n_games: u32,
    max_states: usize,
    stride: u64,
    max_steps: u32,
    encoder: &dyn Encoder,
    pimc_samples: u32,
    pimc_cap: u32,
    pimc_candidates: usize,
    seed: u64,
) -> (Vec<Vec<f32>>, Vec<f32>) {
    let mut x: Vec<Vec<f32>> = Vec::new();
    let mut y: Vec<f32> = Vec::new();
    let decks = vec![deck.to_vec(), deck.to_vec()];
    let stride = stride.max(1);
    let per_game = (max_states / (2 * n_games.max(1) as usize)).max(1);

    // One teacher PIMC, rng advancing across all labeled states.
    let mut teacher = PimcPolicy::with_budget(
        seed ^ 0x50D1_CE5E_ED00_0000,
        decks.clone(),
        pimc_samples,
        pimc_cap,
        pimc_candidates,
    );

    'games: for g in 0..n_games {
        if x.len() >= max_states {
            break;
        }
        let mut pa = RandomStatePolicy::new(seed.wrapping_add(g as u64 * 2 + 1));
        let mut pb = RandomStatePolicy::new(seed.wrapping_add(g as u64 * 2 + 2));
        let (mut state, mut yld) = new_game(decks.clone(), registry, seed.wrapping_add(g as u64));
        let mut steps = 0u32;
        let mut decisions = 0u64;
        let mut labeled = 0usize;
        loop {
            match yld {
                EngineYield::GameOver(_) => break,
                EngineYield::PendingDecision { player, legal_actions, .. } => {
                    if steps >= max_steps || legal_actions.is_empty() {
                        break;
                    }
                    if legal_actions.len() > 1 {
                        if labeled < per_game && decisions % stride == 0 {
                            let scored =
                                teacher.score_actions(&state, registry, player, &legal_actions);
                            let v = scored
                                .iter()
                                .map(|s| s.score)
                                .fold(f32::NEG_INFINITY, f32::max);
                            let v = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
                            for p in 0..state.num_players() {
                                let label = if p == player { (v + 1.0) / 2.0 } else { (1.0 - v) / 2.0 };
                                x.push(encoder.encode(&state, Some(p)));
                                y.push(label.clamp(0.0, 1.0));
                                if x.len() >= max_states {
                                    break 'games;
                                }
                            }
                            labeled += 1;
                        }
                        decisions += 1;
                    }
                    let action = if player == 0 {
                        pa.choose(&state, registry, player, &legal_actions)
                    } else {
                        pb.choose(&state, registry, player, &legal_actions)
                    };
                    let (s, yy) = step(state, action, registry);
                    state = s;
                    yld = yy;
                    steps += 1;
                }
            }
        }
    }
    (x, y)
}

/// End-to-end DENSE distillation: collect PIMC per-state value targets over a
/// random self-play distribution, standardize, fit logistic regression (soft
/// labels), and return a [`BasicE2Encoder`] [`LinearValue`]. The A/B partner of
/// [`learn_value`] (same encoder + same random-self-play distribution; the only
/// difference is the TARGET — PIMC value vs terminal outcome).
#[allow(clippy::too_many_arguments)]
pub fn learn_value_from_pimc_scores(
    deck: &[CardId],
    registry: &CardRegistry,
    n_games: u32,
    max_states: usize,
    stride: u64,
    max_steps: u32,
    epochs: usize,
    lr: f32,
    l2: f32,
    pimc_samples: u32,
    pimc_cap: u32,
    pimc_candidates: usize,
    seed: u64,
) -> LinearValue {
    let encoder = BasicE2Encoder::for_two_players();
    let (mut x, y) = collect_pimc_value_data(
        deck, registry, n_games, max_states, stride, max_steps, &encoder,
        pimc_samples, pimc_cap, pimc_candidates, seed,
    );
    let (means, stds) = standardize(&mut x);
    let (weights, bias) = train_logistic(&x, &y, epochs, lr, l2);
    LinearValue { encoder, means, stds, weights, bias }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::BASIC_E2_DIM_TWO_PLAYERS;

    /// Fast, NON-ignored smoke test for the RL value pipeline (the slow
    /// learn→yardstick measurements live behind `#[ignore]`). It guards
    /// against silent bit-rot of the self-play → encode → logistic-fit →
    /// value-fn path as the engine evolves: it runs the WHOLE pipeline on
    /// tiny params and checks the value function is plumbed sanely (finite
    /// + bounded; correct terminal sign for winner/loser). It deliberately
    /// does NOT assert win-rate superiority — that's noisy and slow, and is
    /// what the `#[ignore]` tournaments measure.
    #[test]
    fn smoke_value_pipeline_runs_and_value_is_sane() {
        use crate::search::{MaterialValue, RandomStatePolicy, ValueFn};
        use arcana_core::state::GameResult;

        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);

        // 1) The full pipeline (self-play → encode → logistic fit) runs on
        //    tiny params without panicking, and yields a finite, bounded value.
        let lv = learn_value(
            &deck, &reg, /*n_games=*/ 2, /*max_steps=*/ 200,
            &|s| Box::new(RandomStatePolicy::new(s)),
            /*epochs=*/ 10, /*lr=*/ 0.3, /*l2=*/ 1e-4, /*seed=*/ 1);
        let (start, _y) = new_game(vec![deck.clone(), deck.clone()], &reg, 5);
        let v = lv.value(&start, 0);
        assert!(v.is_finite() && (-1.0..=1.0).contains(&v),
            "learned value must be finite & bounded, got {v}");

        // 2) Terminal-outcome plumbing: a won game scores positive for the
        //    winner and negative for the loser — for BOTH the learned value
        //    and the hand-tuned material leaf.
        let mut won = start.clone();
        won.result = Some(GameResult::Win(0));
        assert!(lv.value(&won, 0) > 0.0 && lv.value(&won, 1) < 0.0,
            "learned value: winner positive, loser negative");
        assert!(MaterialValue.value(&won, 0) > 0.0 && MaterialValue.value(&won, 1) < 0.0,
            "material value: winner positive, loser negative");
    }

    /// DIAGNOSTIC (non-asserting): why is the learned value a worse search
    /// leaf than MaterialValue (both baselines showed it)? Hypothesis: the
    /// value learned from weak (random) self-play is FLAT — under random
    /// continuation, outcomes barely depend on the position, so the fitted
    /// win-prob has little discriminative spread and is a poor leaf. This
    /// measures, on the SAME mid-game self-play states: spread (std/range)
    /// of learned vs material value, their correlation, and which better
    /// predicts the eventual MC outcome (log-loss). Run in release:
    ///   cargo test -p arcana-ai --release --lib \
    ///     learn::tests::diagnose_learned_vs_material_value -- --ignored --nocapture
    #[test]
    #[ignore]
    fn diagnose_learned_vs_material_value() {
        use crate::search::{MaterialValue, RandomStatePolicy, StatePolicy, ValueFn};

        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let lv = learn_value(
            &deck, &reg, 30, 4000,
            &|s| Box::new(RandomStatePolicy::new(s)), 300, 0.3, 1e-4, 1);
        let mv = MaterialValue;

        // Collect mid-game states (p0 perspective) + eventual MC outcome.
        let mut states: Vec<GameState> = Vec::new();
        let mut outcomes: Vec<f32> = Vec::new();
        for g in 0u64..20 {
            let mut pa = RandomStatePolicy::new(1000 + g * 2);
            let mut pb = RandomStatePolicy::new(1001 + g * 2);
            let (mut s, mut y) = new_game(vec![deck.clone(), deck.clone()], &reg, 500 + g);
            let mut snap: Vec<GameState> = Vec::new();
            let mut steps = 0u32;
            let res = loop {
                match y {
                    EngineYield::GameOver(r) => break r,
                    EngineYield::PendingDecision { player, legal_actions, .. } => {
                        if steps >= 4000 || legal_actions.is_empty() { break GameResult::Draw; }
                        if steps % 7 == 0 { snap.push(s.clone()); }
                        let a = if player == 0 {
                            pa.choose(&s, &reg, player, &legal_actions)
                        } else {
                            pb.choose(&s, &reg, player, &legal_actions)
                        };
                        let (ns, ny) = step(s, a, &reg); s = ns; y = ny; steps += 1;
                    }
                }
            };
            let label = match res {
                GameResult::Win(0) => 1.0, GameResult::Win(_) => 0.0,
                GameResult::Eliminated(0) => 0.0, GameResult::Eliminated(_) => 1.0,
                GameResult::Draw => 0.5,
            };
            for st in snap { states.push(st); outcomes.push(label); }
        }

        let lvs: Vec<f32> = states.iter().map(|s| lv.value(s, 0)).collect();
        let mvs: Vec<f32> = states.iter().map(|s| mv.value(s, 0)).collect();

        fn stats(v: &[f32]) -> (f32, f32, f32, f32) {
            let n = v.len() as f32;
            let mean = v.iter().sum::<f32>() / n;
            let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / n;
            (mean, var.sqrt(),
             v.iter().cloned().fold(f32::INFINITY, f32::min),
             v.iter().cloned().fold(f32::NEG_INFINITY, f32::max))
        }
        fn pearson(a: &[f32], b: &[f32]) -> f32 {
            let n = a.len() as f32;
            let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
            let mut cov = 0.0; let mut va = 0.0; let mut vb = 0.0;
            for (x, yv) in a.iter().zip(b) {
                cov += (x - ma) * (yv - mb); va += (x - ma).powi(2); vb += (yv - mb).powi(2);
            }
            cov / (va.sqrt() * vb.sqrt()).max(1e-9)
        }
        // value in [-1,1] → prob; log-loss vs MC outcome.
        fn logloss(v: &[f32], y: &[f32]) -> f32 {
            let n = v.len() as f32;
            v.iter().zip(y).map(|(vi, yi)| {
                let p = ((vi + 1.0) / 2.0).clamp(1e-4, 1.0 - 1e-4);
                -(yi * p.ln() + (1.0 - yi) * (1.0 - p).ln())
            }).sum::<f32>() / n
        }

        let (lm, ls, lmin, lmax) = stats(&lvs);
        let (mm, ms, mmin, mmax) = stats(&mvs);
        println!("\n=== learned-vs-material value diagnosis ({} states) ===", states.len());
        println!("learned : mean={lm:+.3} std={ls:.3} range=[{lmin:+.3},{lmax:+.3}]");
        println!("material: mean={mm:+.3} std={ms:.3} range=[{mmin:+.3},{mmax:+.3}]");
        println!("corr(learned,material) = {:.3}", pearson(&lvs, &mvs));
        println!("log-loss  learned={:.4}  material={:.4}  (lower=better outcome predictor)",
            logloss(&lvs, &outcomes), logloss(&mvs, &outcomes));
        println!("interpretation: learned std << material std ⇒ flat value (poor leaf);");
        println!("                low corr + worse log-loss ⇒ learned fit is weak.");
    }

    /// DIAGNOSTIC (non-asserting): the overfit finding predicts that MORE
    /// training games should drop out-of-sample log-loss toward / below
    /// material's. Trains on 50/150/300 random self-play games and scores
    /// each on a FIXED held-out set of fresh-game states (apples-to-apples)
    /// vs MaterialValue + the always-0.5 baseline. If log-loss falls below
    /// material's ~0.54 with more data, the learner works given enough
    /// games (the tournaments under-trained at 24-30); if it plateaus
    /// above, the bottleneck is features/calibration, not data. Release:
    ///   cargo test -p arcana-ai --release --lib \
    ///     learn::tests::diagnose_value_learning_curve -- --ignored --nocapture
    #[test]
    #[ignore]
    fn diagnose_value_learning_curve() {
        use crate::search::{MaterialValue, RandomStatePolicy, StatePolicy, ValueFn};

        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);

        // Fixed held-out set: fresh games, seeds disjoint from training.
        let mut states: Vec<GameState> = Vec::new();
        let mut outcomes: Vec<f32> = Vec::new();
        for g in 9000u64..9024 {
            let mut pa = RandomStatePolicy::new(g * 2);
            let mut pb = RandomStatePolicy::new(g * 2 + 1);
            let (mut s, mut y) = new_game(vec![deck.clone(), deck.clone()], &reg, g);
            let mut snap: Vec<GameState> = Vec::new();
            let mut steps = 0u32;
            let res = loop {
                match y {
                    EngineYield::GameOver(r) => break r,
                    EngineYield::PendingDecision { player, legal_actions, .. } => {
                        if steps >= 4000 || legal_actions.is_empty() { break GameResult::Draw; }
                        if steps % 7 == 0 { snap.push(s.clone()); }
                        let a = if player == 0 {
                            pa.choose(&s, &reg, player, &legal_actions)
                        } else {
                            pb.choose(&s, &reg, player, &legal_actions)
                        };
                        let (ns, ny) = step(s, a, &reg); s = ns; y = ny; steps += 1;
                    }
                }
            };
            let label = match res {
                GameResult::Win(0) => 1.0, GameResult::Win(_) => 0.0,
                GameResult::Eliminated(0) => 0.0, GameResult::Eliminated(_) => 1.0,
                GameResult::Draw => 0.5,
            };
            for st in snap { states.push(st); outcomes.push(label); }
        }

        fn oos_logloss(states: &[GameState], y: &[f32], vf: &dyn ValueFn) -> f32 {
            let n = states.len() as f32;
            states.iter().zip(y).map(|(s, yi)| {
                let p = ((vf.value(s, 0) + 1.0) / 2.0).clamp(1e-4, 1.0 - 1e-4);
                -(yi * p.ln() + (1.0 - yi) * (1.0 - p).ln())
            }).sum::<f32>() / n
        }

        println!("\n=== value learning curve ({} held-out states) ===", states.len());
        println!("baseline (always 0.5) log-loss = {:.4}", 0.693_f32);
        println!("material            log-loss = {:.4}", oos_logloss(&states, &outcomes, &MaterialValue));
        for &n_games in &[50u32, 150, 300] {
            let lv = learn_value(
                &deck, &reg, n_games, 4000,
                &|s| Box::new(RandomStatePolicy::new(s)), 300, 0.3, 1e-4, 7);
            println!("learned (n={n_games:>3} games) log-loss = {:.4}",
                oos_logloss(&states, &outcomes, &lv));
        }
    }

    /// FAST smoke for the DENSE PIMC-value distillation path: collection yields
    /// soft labels in [0,1] over some states, and the end-to-end learner produces
    /// a finite, bounded value. Tiny params; does NOT assert win-rate (that's the
    /// #[ignore] capsule experiment).
    #[test]
    fn pimc_value_distill_smoke() {
        use crate::search::ValueFn;
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 5);

        let enc = BasicE2Encoder::for_two_players();
        // n_games=1, max_states=8, stride=2, max_steps=400, PIMC 2/30/6, seed 1.
        let (x, y) = collect_pimc_value_data(&deck, &reg, 1, 8, 2, 400, &enc, 2, 30, 6, 1);
        assert!(!x.is_empty(), "should collect at least one labeled state");
        assert_eq!(x.len(), y.len());
        assert!(y.iter().all(|&l| (0.0..=1.0).contains(&l)), "soft labels must be in [0,1]");

        let lv = learn_value_from_pimc_scores(&deck, &reg, 1, 8, 2, 400, 20, 0.3, 1e-4, 2, 30, 6, 1);
        let (s, _y) = new_game(vec![deck.clone(), deck.clone()], &reg, 5);
        let v = lv.value(&s, 0);
        assert!(v.is_finite() && (-1.0..=1.0).contains(&v), "dense value out of range: {v}");
    }

    /// Logistic regression learns a linearly-separable toy problem: feature 0
    /// positive ⇒ label 1. After training, a clearly-positive input scores
    /// well above a clearly-negative one.
    #[test]
    fn train_logistic_separates_toy_data() {
        let mut x = Vec::new();
        let mut y = Vec::new();
        for i in 0..200 {
            let s = if i % 2 == 0 { 1.0 } else { -1.0 };
            x.push(vec![s, 0.3 * s]);
            y.push(if s > 0.0 { 1.0 } else { 0.0 });
        }
        let (w, b) = train_logistic(&x, &y, 300, 0.5, 0.0);
        let pos = sigmoid(b + w[0] * 1.0 + w[1] * 0.3);
        let neg = sigmoid(b + w[0] * -1.0 + w[1] * -0.3);
        assert!(pos > 0.8, "positive should score high, got {pos}");
        assert!(neg < 0.2, "negative should score low, got {neg}");
    }

    /// The full pipeline runs on a few real self-play games and produces a
    /// LinearValue that gives sane (finite, in-range) evaluations.
    #[test]
    fn learn_value_pipeline_runs() {
        use crate::search::RandomStatePolicy;
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let lv = learn_value(
            &deck, &reg, 3, 2000,
            &|s| Box::new(RandomStatePolicy::new(s)),
            50, 0.3, 1e-4, 1);
        let (state, _y) = new_game(vec![deck.clone(), deck.clone()], &reg, 5);
        let v = lv.value(&state, 0);
        assert!(v.is_finite() && (-1.0..=1.0).contains(&v), "value out of range: {v}");
    }

    /// PAYOFF (non-asserting measurement): learn a value from greedy(material)
    /// self-play, then round-robin greedy(learned) against random,
    /// greedy(material) and PIMC. Two findings from a representative run:
    ///   ranking: pimc(35) > random(22) > g-learned(15) > g-material(0)
    /// (1) the learned 123-feature linear value BEATS the hand-tuned 6-term
    /// material value head-to-head (g-learned 12-0 g-material) — learning helped;
    /// (2) but 1-ply greedy on ANY static value is myopic and loses to random:
    /// declaring attackers doesn't immediately raise material/board (combat
    /// damage resolves later), so greedy never attacks and can't close games.
    /// PIMC dominates because its rollouts supply the missing lookahead. The
    /// real payoff is therefore a learned value used as a SEARCH LEAF, not a
    /// greedy evaluator. Non-asserting (the comparison is the result).
    /// #[ignore], run in release.
    #[test]
    #[ignore]
    fn greedy_learned_vs_baselines() {
        use crate::search::{
            round_robin, GreedyValuePolicy, MaterialValue, PimcPolicy, RandomStatePolicy,
            StatePolicy,
        };
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);

        // Learn from reasonable (greedy-material) self-play, on-distribution
        // for the greedy policy we'll deploy.
        let lv = learn_value(
            &deck, &reg, 24, 4000,
            &|s| Box::new(GreedyValuePolicy::new(Box::new(MaterialValue), s)),
            300, 0.3, 1e-4, 1);

        let f_rand = |s: u64| -> Box<dyn StatePolicy> { Box::new(RandomStatePolicy::new(s)) };
        let f_gm = |s: u64| -> Box<dyn StatePolicy> {
            Box::new(GreedyValuePolicy::new(Box::new(MaterialValue), s)) };
        let lv_c = lv.clone();
        let f_gl = move |s: u64| -> Box<dyn StatePolicy> {
            Box::new(GreedyValuePolicy::new(Box::new(lv_c.clone()), s)) };
        let dp = deck.clone();
        let f_pimc = move |s: u64| -> Box<dyn StatePolicy> {
            Box::new(PimcPolicy::with_budget(s, vec![dp.clone(), dp.clone()], 15, 150, 10)) };

        let names: &[(&str, &dyn Fn(u64) -> Box<dyn StatePolicy>)] =
            &[("random", &f_rand), ("g-material", &f_gm), ("g-learned", &f_gl), ("pimc", &f_pimc)];
        let rr = round_robin(names, &deck, &reg, 12, 4000);
        println!("Learned-value tournament:\n{}", rr.format_table());
    }

    /// PAYOFF (non-asserting): the learned value as a SEARCH LEAF. ValueMcPolicy
    /// runs short rollouts (lookahead, so not myopic) and scores the leaf with a
    /// ValueFn — so this A/Bs vmc(learned) vs vmc(material) with everything else
    /// identical, plus random and PIMC as reference. The value is learned from
    /// RANDOM self-play (which actually attacks, unlike greedy-material), so it
    /// sees combat→damage→win. Tells us whether the learned leaf beats the
    /// hand-tuned leaf inside a search. #[ignore], run in release.
    #[test]
    #[ignore]
    fn value_mc_learned_vs_material() {
        use crate::search::{
            round_robin, MaterialValue, PimcPolicy, RandomStatePolicy, StatePolicy, ValueMcPolicy,
        };
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);

        // Train on 150 games, not 30: the learning-curve diagnostic showed
        // the value is overfit (worse-than-chance) at ~30 games but a
        // BETTER outcome predictor than material by ~150.
        let lv = learn_value(
            &deck, &reg, 150, 4000,
            &|s| Box::new(RandomStatePolicy::new(s)),
            300, 0.3, 1e-4, 1);

        let f_rand = |s: u64| -> Box<dyn StatePolicy> { Box::new(RandomStatePolicy::new(s)) };
        let f_vm = |s: u64| -> Box<dyn StatePolicy> {
            Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 6, 25, 10)) };
        let lv_c = lv.clone();
        let f_vl = move |s: u64| -> Box<dyn StatePolicy> {
            Box::new(ValueMcPolicy::with_budget(Box::new(lv_c.clone()), s, 6, 25, 10)) };
        let dp = deck.clone();
        let f_pimc = move |s: u64| -> Box<dyn StatePolicy> {
            Box::new(PimcPolicy::with_budget(s, vec![dp.clone(), dp.clone()], 15, 150, 10)) };

        let names: &[(&str, &dyn Fn(u64) -> Box<dyn StatePolicy>)] = &[
            ("random", &f_rand), ("vmc-material", &f_vm), ("vmc-learned", &f_vl), ("pimc", &f_pimc),
        ];
        let rr = round_robin(names, &deck, &reg, 10, 4000);
        println!("Value-MC leaf tournament:\n{}", rr.format_table());
    }

    #[test]
    fn projected_linear_roundtrip_and_hidden_card_blindness() {
        use arcana_core::objects::ObjectId;
        use arcana_core::zones::Zone;

        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let (s, _y) = new_game(vec![deck.clone(), deck], &reg, 5);

        let d = BASIC_E2_DIM_TWO_PLAYERS;
        let weights: Vec<f32> = (0..d).map(|j| ((j % 7) as f32 - 3.0) * 0.1).collect();
        let orig = ProjectedLinearValue::new(vec![0.0; d], vec![1.0; d], weights.clone(), 0.05)
            .expect("valid linear");
        let bytes = orig.to_bytes();
        let loaded = ProjectedLinearValue::from_bytes(&bytes).expect("valid AWGT linear");
        assert_eq!(orig.value(&s, 0).to_bits(), loaded.value(&s, 0).to_bits());

        let swap = |st: &mut GameState, a: ObjectId, b: ObjectId| {
            let take = |st: &GameState, id: ObjectId| {
                let o = st.objects.get(id).unwrap();
                (o.card_id, o.characteristics.clone(), o.abilities.clone())
            };
            let (ia, ib) = (take(st, a), take(st, b));
            for (id, (card, chars, abilities)) in [(a, ib), (b, ia)] {
                let o = st.objects.get_mut(id).unwrap();
                o.card_id = card;
                o.characteristics = chars;
                o.abilities = abilities;
            }
        };
        let land_and_spell = |st: &GameState, from: Zone, to: Zone| {
            let land = st.objects.ids_in_zone_sorted(from).into_iter()
                .find(|&id| st.objects.get(id).unwrap().is_land()).expect("a land");
            let spell = st.objects.ids_in_zone_sorted(to).into_iter()
                .find(|&id| !st.objects.get(id).unwrap().is_land()).expect("a nonland");
            (land, spell)
        };

        let raw = LinearValue {
            encoder: BasicE2Encoder::for_two_players(),
            means: vec![0.0; d],
            stds: vec![1.0; d],
            weights,
            bias: 0.05,
        };

        // 1. Opponent hand vs library: raw leaks, projected is blind.
        let mut opp_hand = s.clone();
        let (land, spell) = land_and_spell(&s, Zone::Hand(1), Zone::Library(1));
        swap(&mut opp_hand, land, spell);
        assert_ne!(raw.value(&s, 0).to_bits(), raw.value(&opp_hand, 0).to_bits());
        assert_eq!(loaded.value(&s, 0).to_bits(), loaded.value(&opp_hand, 0).to_bits());

        // 2. Both library orders: projected is blind.
        for p in [0u8, 1u8] {
            let mut lib_swap = s.clone();
            let lib = &s.player(p).library_top_to_bottom;
            let top = lib[0];
            let top_land = s.objects.get(top).unwrap().is_land();
            let other = *lib.iter().find(|&&id| s.objects.get(id).unwrap().is_land() != top_land).unwrap();
            swap(&mut lib_swap, top, other);
            assert_eq!(
                loaded.value(&s, 0).to_bits(),
                loaded.value(&lib_swap, 0).to_bits(),
                "ProjectedLinearValue leaked player {p}'s library order"
            );
        }

        // 3. Opponent face-down permanent: raw leaks, projected is blind.
        let (land, spell) = land_and_spell(&s, Zone::Library(1), Zone::Library(1));
        let mut fd_a = s.clone();
        fd_a.objects.set_zone(land, Zone::Battlefield);
        fd_a.objects.get_mut(land).unwrap().status.face_down = true;
        let mut fd_b = fd_a.clone();
        swap(&mut fd_b, land, spell);
        assert_ne!(raw.value(&fd_a, 0).to_bits(), raw.value(&fd_b, 0).to_bits());
        assert_eq!(loaded.value(&fd_a, 0).to_bits(), loaded.value(&fd_b, 0).to_bits());

        // 4. Mover's own hand: projected DOES respond (not vacuously blind).
        let mut own_hand = s.clone();
        let (land, spell) = land_and_spell(&s, Zone::Hand(0), Zone::Library(0));
        swap(&mut own_hand, land, spell);
        assert_ne!(
            loaded.value(&s, 0).to_bits(),
            loaded.value(&own_hand, 0).to_bits(),
            "ProjectedLinearValue must still see the mover's own hand"
        );
    }

    /// A2.4 guard: `ProjectedLinearValue` `AWGT` v2 round-trips `CreaturePtMode`
    /// (`Printed` and `Computed`), rejects unknown encoder codes, and binds the
    /// `Computed` encoder so `+1/+1` counters on a `0/0` creature affect `win_prob`.
    #[test]
    fn awgt_v2_roundtrip_binds_computed_pt_linear() {
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::types::{CounterKind, PtValue, TypeLine};
        use arcana_core::zones::Zone;

        let d = BASIC_E2_DIM_TWO_PLAYERS;
        let means = vec![0.0f32; d];
        let stds = vec![1.0f32; d];
        let mut weights = vec![0.0f32; d];
        weights[27] = 1.5; // player-0 total_power
        weights[28] = 0.7; // player-0 total_toughness

        let printed = ProjectedLinearValue::new(means.clone(), stds.clone(), weights.clone(), 0.0)
            .expect("printed linear");
        assert_eq!(printed.pt_mode(), CreaturePtMode::Printed);

        let v1_bytes = printed.to_bytes();
        let dec_v1 = ProjectedLinearValue::from_bytes(&v1_bytes).expect("v1 decode");
        assert_eq!(dec_v1.pt_mode(), CreaturePtMode::Printed);

        let v2_p_bytes = printed.to_bytes_v2();
        assert_eq!(v2_p_bytes.len(), v1_bytes.len() + 4);
        let dec_v2_p = ProjectedLinearValue::from_bytes(&v2_p_bytes).expect("v2 printed decode");
        assert_eq!(dec_v2_p.pt_mode(), CreaturePtMode::Printed);

        let computed = ProjectedLinearValue::new_with_pt_mode(
            means, stds, weights, 0.0, CreaturePtMode::Computed,
        )
        .expect("computed linear");
        let v2_c_bytes = computed.to_bytes();
        assert_eq!(v2_c_bytes.len(), v1_bytes.len() + 4);
        let dec_v2_c = ProjectedLinearValue::from_bytes(&v2_c_bytes).expect("v2 computed decode");
        assert_eq!(dec_v2_c.pt_mode(), CreaturePtMode::Computed);

        let mut bad = v2_c_bytes.clone();
        bad[24..28].copy_from_slice(&99u32.to_le_bytes());
        assert!(ProjectedLinearValue::from_bytes(&bad).is_err());

        let mut s0 = GameState::new(2, 1);
        let mut ch = Characteristics::default();
        ch.types = TypeLine(TypeLine::CREATURE);
        ch.power = Some(PtValue::Fixed(0));
        ch.toughness = Some(PtValue::Fixed(0));
        s0.objects.insert(GameObject::new(1, 0, Zone::Battlefield, 0, ch));
        let mut s1 = s0.clone();
        s1.objects.get_mut(1).unwrap().add_counters(CounterKind::PlusOnePlusOne, 5);

        assert_eq!(dec_v2_p.win_prob(&s0, 0).to_bits(), dec_v2_p.win_prob(&s1, 0).to_bits());
        assert_ne!(dec_v2_c.win_prob(&s0, 0).to_bits(), dec_v2_c.win_prob(&s1, 0).to_bits());

        // A2.5 guard: BasicE3 (`dim = 167`, `code = 3`) round-trips, responds to E3-only
        // features (planeswalker loyalty at index 123 + 3 = 126), and rejects dim/code mismatch.
        let d3 = BASIC_E3_DIM_TWO_PLAYERS;
        let mut w3 = vec![0.0f32; d3];
        w3[BASIC_E2_DIM_TWO_PLAYERS + 3] = 2.0; // player-0 total_loyalty
        let e3 = ProjectedLinearValue::new_with_encoder(
            vec![0.0; d3],
            vec![1.0; d3],
            w3,
            0.0,
            LeafEncoderKind::BasicE3,
        )
        .expect("e3 linear");
        let e3_bytes = e3.to_bytes();
        assert_eq!(e3_bytes.len(), 28 + 4 * (3 * d3 + 1));
        let dec_e3 = ProjectedLinearValue::from_bytes(&e3_bytes).expect("e3 decode");
        assert_eq!(dec_e3.encoder_kind(), LeafEncoderKind::BasicE3);

        // Tamper encoder_code 3 -> 2 on 167-dim payload -> must fail dim/code mismatch.
        let mut bad_dim = e3_bytes.clone();
        bad_dim[24..28].copy_from_slice(&2u32.to_le_bytes());
        assert!(ProjectedLinearValue::from_bytes(&bad_dim).is_err());

        // Tamper encoder_code 2 -> 3 on 123-dim payload -> must fail dim/code mismatch.
        let mut bad_code = v2_c_bytes.clone();
        bad_code[24..28].copy_from_slice(&3u32.to_le_bytes());
        assert!(ProjectedLinearValue::from_bytes(&bad_code).is_err());

        let mut pw0 = GameState::new(2, 1);
        let mut pw_ch = Characteristics::default();
        pw_ch.types = TypeLine(TypeLine::PLANESWALKER);
        pw0.objects.insert(GameObject::new(1, 0, Zone::Battlefield, 0, pw_ch));
        let mut pw1 = pw0.clone();
        pw1.objects.get_mut(1).unwrap().add_counters(CounterKind::Loyalty, 4);
        assert_ne!(dec_e3.win_prob(&pw0, 0).to_bits(), dec_e3.win_prob(&pw1, 0).to_bits());
    }
}
