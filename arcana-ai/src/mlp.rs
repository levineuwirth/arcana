// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! RL P3c: a small NONLINEAR value function — a one-hidden-layer MLP learned
//! from self-play, the rung past the linear [`crate::learn::LinearValue`].
//!
//! The linear logistic value (123 card-aware features) beats random as a
//! [`crate::search::ValueMcPolicy`] leaf but still loses to the hand-tuned
//! [`crate::search::MaterialValue`]. Hypothesis: the linear model is the
//! ceiling, so a nonlinear MLP should close the gap. This module builds the MLP
//! and the measurement that decides it.
//!
//! Pipeline — identical to [`crate::learn`] except the model:
//! 1. [`collect_value_data`] labels self-play states with the eventual outcome
//!    (win=1 / draw=0.5 / loss=0), both perspectives.
//! 2. [`standardize`] zero-means / unit-vars each feature.
//! 3. [`train_mlp`] fits `123 → H → 1` (tanh hidden, sigmoid output) by
//!    full-batch gradient descent on binary cross-entropy with L2 — manual
//!    forward + backprop, no external ML stack.
//! 4. [`MlpValue`] wraps it as a [`ValueFn`]: re-encode + standardize a state and
//!    return `2·σ(net(x)) − 1` in [-1, 1] (terminal result overrides to ±1).
//!
//! Backprop correctness is the main risk; `mlp_learns_xor` is the proof — it
//! learns XOR, which a linear model provably cannot.

use arcana_core::registry::CardRegistry;
use arcana_core::state::{GameResult, GameState};
use arcana_core::types::{CardId, PlayerId};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::information_set::project;
use crate::learn::{collect_value_data, standardize};
use crate::observation::{
    BasicE2Encoder, CreaturePtMode, Encoder, LeafEncoderKind, BASIC_E3_DIM_TWO_PLAYERS,
};
use crate::search::{StatePolicy, ValueFn};

/// Magic header for the `AWGT` v1/v2 binary weight format shared by
/// [`ProjectedMlpValue`] and [`crate::learn::ProjectedLinearValue`].
///
/// - v1 header (24 bytes): `magic | ver=1 | kind | act | d | h` (implicitly `Printed` P/T).
/// - v2 header (28 bytes): `magic | ver=2 | kind | act | d | h | encoder_code`
///   where `encoder_code` is `1` (`BasicE2Printed`, `d=123`), `2` (`BasicE2Computed`, `d=123`),
///   or `3` (`BasicE3`, `d=167`).
pub(crate) const AWGT_MAGIC: &[u8; 4] = b"AWGT";
pub(crate) const AWGT_VERSION: u32 = 1;
pub(crate) const AWGT_VERSION_V2: u32 = 2;
pub(crate) const AWGT_KIND_LINEAR: u32 = 1;
pub(crate) const AWGT_KIND_MLP: u32 = 2;

/// Hidden-layer activation for [`MlpParams`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activation {
    Tanh,
    Relu,
}

impl Activation {
    pub(crate) fn to_code(self) -> u32 {
        match self {
            Activation::Tanh => 1,
            Activation::Relu => 2,
        }
    }

    pub(crate) fn from_code(code: u32) -> Result<Self, String> {
        match code {
            1 => Ok(Activation::Tanh),
            2 => Ok(Activation::Relu),
            other => Err(format!("unknown activation code {other}")),
        }
    }
}

pub(crate) fn write_u32_le(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn write_f32_slice_le(out: &mut Vec<u8>, xs: &[f32]) {
    for &x in xs {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

pub(crate) fn read_u32_le(bytes: &[u8], off: &mut usize) -> Result<u32, String> {
    let end = off.checked_add(4).ok_or_else(|| "offset overflow".to_string())?;
    if end > bytes.len() {
        return Err(format!("unexpected EOF reading u32 at byte {}", *off));
    }
    let v = u32::from_le_bytes([bytes[*off], bytes[*off + 1], bytes[*off + 2], bytes[*off + 3]]);
    *off = end;
    Ok(v)
}

pub(crate) fn read_f32_vec_le(bytes: &[u8], off: &mut usize, len: usize, name: &str) -> Result<Vec<f32>, String> {
    let nbytes = len.checked_mul(4).ok_or_else(|| format!("{name}: length overflow"))?;
    let end = off.checked_add(nbytes).ok_or_else(|| format!("{name}: offset overflow"))?;
    if end > bytes.len() {
        return Err(format!("unexpected EOF reading {name} ({len} floats) at byte {}", *off));
    }
    let mut out = Vec::with_capacity(len);
    for chunk in bytes[*off..end].chunks_exact(4) {
        let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !v.is_finite() {
            return Err(format!("{name} contains non-finite value {v}"));
        }
        out.push(v);
    }
    *off = end;
    Ok(out)
}

fn sigmoid(z: f32) -> f32 {
    1.0 / (1.0 + crate::portable::exp(-z))
}

/// The trained weights of a one-hidden-layer MLP: input `d` → hidden `h`
/// (`activation`) → 1 (sigmoid). Weights are flat `Vec<f32>` (`w1` is row-major
/// `[h][d]`, i.e. `w1[i*d + j]`, matching PyTorch `nn.Linear(d, h).weight`).
/// Kept separate from [`MlpValue`] / [`ProjectedMlpValue`] so the math is
/// testable without a [`GameState`] (see `mlp_learns_xor`).
#[derive(Clone, Debug)]
pub struct MlpParams {
    /// Input dimension.
    pub d: usize,
    /// Hidden width.
    pub h: usize,
    /// Hidden-layer activation (`Tanh` or `Relu`).
    pub activation: Activation,
    /// Hidden weights, row-major `[h][d]` (`w1[i*d + j]`).
    pub w1: Vec<f32>,
    /// Hidden biases `[h]`.
    pub b1: Vec<f32>,
    /// Output weights `[h]`.
    pub w2: Vec<f32>,
    /// Output bias.
    pub b2: f32,
}

impl MlpParams {
    /// Forward pass on an already-standardized input `x` (length `d`): returns
    /// the sigmoid output `σ(net(x)) ∈ [0, 1]` (a win probability).
    pub fn forward(&self, x: &[f32]) -> f32 {
        debug_assert_eq!(x.len(), self.d, "input length must equal d");
        let mut z2 = self.b2;
        for i in 0..self.h {
            let base = i * self.d;
            let mut z1 = self.b1[i];
            for j in 0..self.d {
                z1 += self.w1[base + j] * x[j];
            }
            let a = match self.activation {
                Activation::Tanh => crate::portable::tanh(z1),
                Activation::Relu => z1.max(0.0),
            };
            z2 += self.w2[i] * a;
        }
        sigmoid(z2)
    }
}

/// Fit a `d → hidden → 1` MLP (tanh hidden, sigmoid output) by full-batch
/// gradient descent on binary cross-entropy with L2, mirroring
/// [`crate::learn::train_logistic`]. `x` is assumed already standardized.
///
/// Gradients (BCE + sigmoid output, tanh hidden):
/// * `dL/dz2 = p − y`
/// * `dL/dw2[i] = (p−y)·a1[i]`,  `dL/db2 = (p−y)`
/// * `dL/dz1[i] = (p−y)·w2[i]·(1 − a1[i]²)`  (tanh derivative `1 − a1²`)
/// * `dL/dw1[i][j] = dL/dz1[i]·x[j]`,  `dL/db1[i] = dL/dz1[i]`
///
/// `seed` drives the symmetric-breaking weight init (tanh nets are stuck at a
/// saddle if all hidden units start equal).
#[allow(clippy::too_many_arguments)]
pub fn train_mlp(
    x: &[Vec<f32>],
    y: &[f32],
    hidden: usize,
    epochs: usize,
    lr: f32,
    l2: f32,
    seed: u64,
) -> MlpParams {
    let n = x.len();
    assert!(n > 0 && n == y.len(), "need matching non-empty x/y");
    assert!(hidden > 0, "need at least one hidden unit");
    let d = x[0].len();
    let h = hidden;

    // Symmetry-breaking init: small uniform weights scaled by fan-in (Xavier-ish
    // so tanh starts in its near-linear region rather than saturated).
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let s1 = (1.0 / d as f32).sqrt();
    let s2 = (1.0 / h as f32).sqrt();
    let mut w1: Vec<f32> = (0..h * d).map(|_| (rng.gen::<f32>() * 2.0 - 1.0) * s1).collect();
    let mut b1 = vec![0.0f32; h];
    let mut w2: Vec<f32> = (0..h).map(|_| (rng.gen::<f32>() * 2.0 - 1.0) * s2).collect();
    let mut b2 = 0.0f32;

    let scale = lr / n as f32;
    let mut a1 = vec![0.0f32; h]; // reused per-sample activation buffer
    for _ in 0..epochs {
        let mut gw1 = vec![0.0f32; h * d];
        let mut gb1 = vec![0.0f32; h];
        let mut gw2 = vec![0.0f32; h];
        let mut gb2 = 0.0f32;

        for (xi, &yi) in x.iter().zip(y) {
            // Forward.
            let mut z2 = b2;
            for i in 0..h {
                let base = i * d;
                let mut z1 = b1[i];
                for j in 0..d {
                    z1 += w1[base + j] * xi[j];
                }
                let a = crate::portable::tanh(z1);
                a1[i] = a;
                z2 += w2[i] * a;
            }
            let p = sigmoid(z2);

            // Backward.
            let dz2 = p - yi; // dL/dz2 for BCE with sigmoid output
            gb2 += dz2;
            for i in 0..h {
                gw2[i] += dz2 * a1[i];
                let da1 = dz2 * w2[i];
                let dz1 = da1 * (1.0 - a1[i] * a1[i]); // tanh' = 1 − a²
                gb1[i] += dz1;
                let base = i * d;
                for j in 0..d {
                    gw1[base + j] += dz1 * xi[j];
                }
            }
        }

        // Gradient step with L2 weight decay (biases unregularized), matching
        // train_logistic's `w -= scale·grad + lr·l2·w`.
        for k in 0..h * d {
            w1[k] -= scale * gw1[k] + lr * l2 * w1[k];
        }
        for i in 0..h {
            b1[i] -= scale * gb1[i];
            w2[i] -= scale * gw2[i] + lr * l2 * w2[i];
        }
        b2 -= scale * gb2;
    }

    MlpParams { d, h, activation: Activation::Tanh, w1, b1, w2, b2 }
}

/// A self-play-learned NONLINEAR value: a one-hidden-layer MLP over
/// [`BasicE2Encoder`] features. Implements [`ValueFn`] so it drops into
/// [`crate::search::ValueMcPolicy`] (or any value-based policy). `Clone` so one
/// trained model can seed a fresh policy per game in a tournament.
#[derive(Clone)]
pub struct MlpValue {
    encoder: BasicE2Encoder,
    means: Vec<f32>,
    stds: Vec<f32>,
    params: MlpParams,
}

impl MlpValue {
    /// Win probability for `player` in `[0, 1]` (no terminal override).
    pub fn win_prob(&self, state: &GameState, player: PlayerId) -> f32 {
        let f = self.encoder.encode(state, Some(player));
        let mut x = vec![0.0f32; f.len()];
        for j in 0..f.len() {
            x[j] = (f[j] - self.means[j]) / self.stds[j];
        }
        self.params.forward(&x)
    }
}

impl ValueFn for MlpValue {
    fn value(&self, state: &GameState, player: PlayerId) -> f32 {
        match state.result {
            Some(GameResult::Win(p)) => if p == player { 1.0 } else { -1.0 },
            Some(GameResult::Draw) => 0.0,
            Some(GameResult::Eliminated(p)) => if p == player { -1.0 } else { 1.0 },
            None => 2.0 * self.win_prob(state, player) - 1.0,
        }
    }
}

/// Honest-information MLP value leaf for A2.3: ALWAYS projects `state` to
/// `player`'s view ([`crate::information_set::project`]) before running
/// [`BasicE2Encoder`], so hidden cards (opponent hand composition, library
/// orders, opponent face-down permanents) cannot influence the score even when
/// called on a complete or sampled [`GameState`].
///
/// Loads and saves the `AWGT` v1 binary weight format so weights trained in
/// PyTorch (`nn.Linear(123, h)` → activation → `nn.Linear(h, 1)`) drop straight
/// into [`crate::search::ValueMcPolicy`] with zero transpose and exact `f32`
/// fidelity.
#[derive(Clone, Debug)]
pub struct ProjectedMlpValue {
    encoder: LeafEncoderKind,
    means: Vec<f32>,
    stds: Vec<f32>,
    params: MlpParams,
}

impl ProjectedMlpValue {
    /// Construct from validated standardization vectors and [`MlpParams`]
    /// using the default printed-P/T encoder (A2.3 baseline).
    pub fn new(means: Vec<f32>, stds: Vec<f32>, params: MlpParams) -> Result<Self, String> {
        Self::new_with_encoder(means, stds, params, LeafEncoderKind::BasicE2Printed)
    }

    /// Construct from validated standardization vectors, [`MlpParams`], and an
    /// explicit [`CreaturePtMode`] (A2.4).
    pub fn new_with_pt_mode(
        means: Vec<f32>,
        stds: Vec<f32>,
        params: MlpParams,
        pt_mode: CreaturePtMode,
    ) -> Result<Self, String> {
        Self::new_with_encoder(means, stds, params, LeafEncoderKind::from(pt_mode))
    }

    /// Construct from validated standardization vectors, [`MlpParams`], and an
    /// explicit [`LeafEncoderKind`] (A2.5: supports `BasicE2Printed`,
    /// `BasicE2Computed`, and `BasicE3`).
    pub fn new_with_encoder(
        means: Vec<f32>,
        stds: Vec<f32>,
        params: MlpParams,
        encoder: LeafEncoderKind,
    ) -> Result<Self, String> {
        let d = encoder.dim();
        if params.d != d {
            return Err(format!("expected input dim {d} for {encoder:?}, got {}", params.d));
        }
        if params.h == 0 {
            return Err("hidden width h must be > 0".to_string());
        }
        if means.len() != d || stds.len() != d {
            return Err(format!("means/stds length mismatch: expected {d}, got {}/{}", means.len(), stds.len()));
        }
        if params.w1.len() != params.h * d || params.b1.len() != params.h || params.w2.len() != params.h {
            return Err("MLP parameter slice lengths do not match (d, h)".to_string());
        }
        if means.iter().chain(&stds).chain(&params.w1).chain(&params.b1).chain(&params.w2).any(|v| !v.is_finite())
            || !params.b2.is_finite()
        {
            return Err("MLP parameters contain non-finite values".to_string());
        }
        if let Some((j, &s)) = stds.iter().enumerate().find(|(_, &s)| s <= 0.0) {
            return Err(format!("stds[{j}] must be > 0, got {s}"));
        }
        Ok(Self {
            encoder,
            means,
            stds,
            params,
        })
    }

    /// Which leaf encoder this checkpoint is bound to.
    pub fn encoder_kind(&self) -> LeafEncoderKind {
        self.encoder
    }

    /// Which creature P/T aggregation mode this leaf's encoder uses.
    pub fn pt_mode(&self) -> CreaturePtMode {
        self.encoder.pt_mode()
    }

    /// Deterministic random-weight MLP of width `hidden` for timing pilots and
    /// tests (zero means, unit stds, Xavier-scaled random weights; default `BasicE2Printed`).
    pub fn random_dummy(hidden: usize, activation: Activation, seed: u64) -> Self {
        Self::random_dummy_with_encoder(hidden, activation, LeafEncoderKind::BasicE2Printed, seed)
    }

    /// Deterministic random-weight MLP bound to `encoder` for timing pilots and tests.
    pub fn random_dummy_with_encoder(
        hidden: usize,
        activation: Activation,
        encoder: LeafEncoderKind,
        seed: u64,
    ) -> Self {
        let d = encoder.dim();
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let s1 = (1.0 / d as f32).sqrt();
        let s2 = (1.0 / hidden.max(1) as f32).sqrt();
        let w1: Vec<f32> = (0..hidden * d).map(|_| (rng.gen::<f32>() * 2.0 - 1.0) * s1).collect();
        let b1: Vec<f32> = (0..hidden).map(|_| (rng.gen::<f32>() * 2.0 - 1.0) * 0.1).collect();
        let w2: Vec<f32> = (0..hidden).map(|_| (rng.gen::<f32>() * 2.0 - 1.0) * s2).collect();
        let b2 = 0.0;
        let params = MlpParams { d, h: hidden, activation, w1, b1, w2, b2 };
        Self::new_with_encoder(vec![0.0; d], vec![1.0; d], params, encoder).expect("valid dummy MLP")
    }

    /// Access the underlying parameters (for diagnostics / parity checks).
    pub fn params(&self) -> &MlpParams {
        &self.params
    }

    /// Win probability for `player` in `[0, 1]` from `player`'s projected view
    /// alone (no terminal override).
    pub fn win_prob(&self, state: &GameState, player: PlayerId) -> f32 {
        let obs = project(state, player);
        let d = self.encoder.dim();
        let mut buf = [0.0f32; BASIC_E3_DIM_TWO_PLAYERS];
        let slice = &mut buf[..d];
        self.encoder.encode_two_players_into(&obs.state, Some(player), slice);
        for j in 0..d {
            slice[j] = (slice[j] - self.means[j]) / self.stds[j];
        }
        self.params.forward(slice)
    }

    /// Forward pass on an already-encoded (unstandardized) feature vector,
    /// for PyTorch↔Rust parity checks.
    pub fn win_prob_from_raw_features(&self, features: &[f32]) -> f32 {
        let d = self.encoder.dim();
        assert_eq!(features.len(), d, "feature dim mismatch");
        let mut buf = [0.0f32; BASIC_E3_DIM_TWO_PLAYERS];
        let slice = &mut buf[..d];
        for j in 0..d {
            slice[j] = (features[j] - self.means[j]) / self.stds[j];
        }
        self.params.forward(slice)
    }

    /// Serialize to `AWGT` binary bytes: v1 for `BasicE2Printed` (backwards-compatible
    /// with A2.3), v2 with embedded `encoder_code` for `BasicE2Computed` and `BasicE3`.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self.encoder {
            LeafEncoderKind::BasicE2Printed => self.to_bytes_version(AWGT_VERSION),
            LeafEncoderKind::BasicE2Computed | LeafEncoderKind::BasicE3 => {
                self.to_bytes_version(AWGT_VERSION_V2)
            }
        }
    }

    /// Always serialize to `AWGT` v2 (explicitly recording `encoder_code`).
    pub fn to_bytes_v2(&self) -> Vec<u8> {
        self.to_bytes_version(AWGT_VERSION_V2)
    }

    fn to_bytes_version(&self, version: u32) -> Vec<u8> {
        let d = self.params.d;
        let h = self.params.h;
        let n_floats = 2 * d + h * d + 2 * h + 1;
        let hdr_bytes = if version == AWGT_VERSION_V2 { 28 } else { 24 };
        let mut out = Vec::with_capacity(hdr_bytes + 4 * n_floats);
        out.extend_from_slice(AWGT_MAGIC);
        write_u32_le(&mut out, version);
        write_u32_le(&mut out, AWGT_KIND_MLP);
        write_u32_le(&mut out, self.params.activation.to_code());
        write_u32_le(&mut out, d as u32);
        write_u32_le(&mut out, h as u32);
        if version == AWGT_VERSION_V2 {
            write_u32_le(&mut out, self.encoder.to_code());
        }
        write_f32_slice_le(&mut out, &self.means);
        write_f32_slice_le(&mut out, &self.stds);
        write_f32_slice_le(&mut out, &self.params.w1);
        write_f32_slice_le(&mut out, &self.params.b1);
        write_f32_slice_le(&mut out, &self.params.w2);
        write_f32_slice_le(&mut out, &[self.params.b2]);
        out
    }

    /// Deserialize from `AWGT` v1 (implicitly `BasicE2Printed`) or v2 (explicit `encoder_code`) bytes.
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
        if kind != AWGT_KIND_MLP {
            return Err(format!("expected MLP kind ({AWGT_KIND_MLP}), got {kind}"));
        }
        let activation = Activation::from_code(read_u32_le(bytes, &mut off)?)?;
        let d = read_u32_le(bytes, &mut off)? as usize;
        let h = read_u32_le(bytes, &mut off)? as usize;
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
        let w1 = read_f32_vec_le(bytes, &mut off, h.checked_mul(d).ok_or("h*d overflow")?, "w1")?;
        let b1 = read_f32_vec_le(bytes, &mut off, h, "b1")?;
        let w2 = read_f32_vec_le(bytes, &mut off, h, "w2")?;
        let b2 = read_f32_vec_le(bytes, &mut off, 1, "b2")?[0];
        if off != bytes.len() {
            return Err(format!("trailing bytes in AWGT file: {} remaining", bytes.len() - off));
        }
        Self::new_with_encoder(means, stds, MlpParams { d, h, activation, w1, b1, w2, b2 }, encoder)
    }

    pub fn to_file(&self, path: impl AsRef<std::path::Path>) -> Result<(), String> {
        std::fs::write(path, self.to_bytes()).map_err(|e| format!("write AWGT file: {e}"))
    }

    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("read AWGT file: {e}"))?;
        Self::from_bytes(&bytes)
    }
}

impl ValueFn for ProjectedMlpValue {
    fn value(&self, state: &GameState, player: PlayerId) -> f32 {
        match state.result {
            Some(GameResult::Win(p)) => if p == player { 1.0 } else { -1.0 },
            Some(GameResult::Draw) => 0.0,
            Some(GameResult::Eliminated(p)) => if p == player { -1.0 } else { 1.0 },
            None => 2.0 * self.win_prob(state, player) - 1.0,
        }
    }
}

/// End-to-end: collect self-play data with `make_policy`, standardize, fit the
/// MLP, and return the [`MlpValue`]. Mirrors [`crate::learn::learn_value`].
#[allow(clippy::too_many_arguments)]
pub fn train_mlp_value(
    deck: &[CardId],
    registry: &CardRegistry,
    n_games: u32,
    max_steps: u32,
    make_policy: &dyn Fn(u64) -> Box<dyn StatePolicy>,
    hidden: usize,
    epochs: usize,
    lr: f32,
    l2: f32,
    seed: u64,
) -> MlpValue {
    let encoder = BasicE2Encoder::for_two_players();
    let (mut x, y) =
        collect_value_data(deck, registry, n_games, max_steps, make_policy, &encoder, seed);
    let (means, stds) = standardize(&mut x);
    let params = train_mlp(&x, &y, hidden, epochs, lr, l2, seed);
    MlpValue { encoder, means, stds, params }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::BASIC_E2_DIM_TWO_PLAYERS;

    /// KEY CORRECTNESS CHECK: the MLP learns XOR — a nonlinear pattern a linear
    /// model provably cannot separate. Inputs in {−1, +1}; label is "exactly one
    /// input positive". After full-batch training the net classifies all four
    /// points correctly with confident margins. If backprop were wrong this
    /// would not converge (a linear model is stuck at 50%).
    #[test]
    fn mlp_learns_xor() {
        let x = vec![
            vec![-1.0, -1.0],
            vec![-1.0, 1.0],
            vec![1.0, -1.0],
            vec![1.0, 1.0],
        ];
        let y = vec![0.0, 1.0, 1.0, 0.0];
        let p = train_mlp(&x, &y, 8, 4000, 0.5, 0.0, 7);
        let preds: Vec<f32> = x.iter().map(|xi| p.forward(xi)).collect();
        // Each prediction must land on the correct side, confidently.
        for (xi, (&pred, &yi)) in x.iter().zip(preds.iter().zip(&y)) {
            if yi > 0.5 {
                assert!(pred > 0.8, "XOR-true point {xi:?} should score high, got {pred}");
            } else {
                assert!(pred < 0.2, "XOR-false point {xi:?} should score low, got {pred}");
            }
        }
    }

    /// A purely linear model fails the same XOR problem — a 0-hidden sanity foil
    /// so the test above can't pass by accident (it confirms XOR is genuinely
    /// non-linearly-separable, not that our setup is trivial). Reuses the linear
    /// trainer; best-case accuracy is 50%, so at least one point is misclassified.
    #[test]
    fn linear_cannot_learn_xor() {
        use crate::learn::train_logistic;
        let x = vec![
            vec![-1.0, -1.0],
            vec![-1.0, 1.0],
            vec![1.0, -1.0],
            vec![1.0, 1.0],
        ];
        let y = vec![0.0, 1.0, 1.0, 0.0];
        let (w, b) = train_logistic(&x, &y, 4000, 0.5, 0.0);
        let sig = |xi: &[f32]| 1.0 / (1.0 + (-(b + w[0] * xi[0] + w[1] * xi[1])).exp());
        let correct = x.iter().zip(&y).filter(|(xi, &yi)| (sig(xi) > 0.5) == (yi > 0.5)).count();
        assert!(correct < 4, "linear model should NOT separate XOR, got {correct}/4 correct");
    }

    /// The full pipeline runs on a few real self-play games and produces an
    /// MlpValue that gives sane (finite, in-range) evaluations.
    #[test]
    fn train_mlp_value_pipeline_runs() {
        use crate::search::RandomStatePolicy;
        use arcana_core::engine::new_game;
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let mv = train_mlp_value(
            &deck, &reg, 3, 2000,
            &|s| Box::new(RandomStatePolicy::new(s)),
            16, 50, 0.3, 1e-4, 1);
        let (state, _y) = new_game(vec![deck.clone(), deck.clone()], &reg, 5);
        let v = mv.value(&state, 0);
        assert!(v.is_finite() && (-1.0..=1.0).contains(&v), "value out of range: {v}");
    }

    /// PAYOFF (non-asserting measurement): the MLP value as a SEARCH LEAF, A/B'd
    /// against the linear learned value and the hand-tuned material value, with
    /// IDENTICAL ValueMc budget for all three. random + PIMC are references.
    /// Both learned values are trained from RANDOM self-play (matches the
    /// existing `value_mc_learned_vs_material` measurement so it's comparable).
    /// This decides whether the nonlinear MLP closes the gap to material that the
    /// linear model could not. #[ignore], run in release.
    #[test]
    #[ignore]
    fn value_mc_mlp_vs_material_and_linear() {
        use crate::learn::learn_value;
        use crate::search::{
            round_robin, MaterialValue, PimcPolicy, RandomStatePolicy, StatePolicy, ValueMcPolicy,
        };
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);

        // Both learned values trained from RANDOM self-play (which actually
        // attacks, so it sees combat→damage→win), same data regime.
        let lv = learn_value(
            &deck, &reg, 30, 4000,
            &|s| Box::new(RandomStatePolicy::new(s)),
            300, 0.3, 1e-4, 1);
        let mv = train_mlp_value(
            &deck, &reg, 30, 4000,
            &|s| Box::new(RandomStatePolicy::new(s)),
            32, 300, 0.3, 1e-4, 1);

        let f_rand = |s: u64| -> Box<dyn StatePolicy> { Box::new(RandomStatePolicy::new(s)) };
        let f_vm = |s: u64| -> Box<dyn StatePolicy> {
            Box::new(ValueMcPolicy::with_budget(Box::new(MaterialValue), s, 6, 25, 10)) };
        let lv_c = lv.clone();
        let f_vl = move |s: u64| -> Box<dyn StatePolicy> {
            Box::new(ValueMcPolicy::with_budget(Box::new(lv_c.clone()), s, 6, 25, 10)) };
        let mv_c = mv.clone();
        let f_vmlp = move |s: u64| -> Box<dyn StatePolicy> {
            Box::new(ValueMcPolicy::with_budget(Box::new(mv_c.clone()), s, 6, 25, 10)) };
        let dp = deck.clone();
        let f_pimc = move |s: u64| -> Box<dyn StatePolicy> {
            Box::new(PimcPolicy::with_budget(s, vec![dp.clone(), dp.clone()], 15, 150, 10)) };

        let names: &[(&str, &dyn Fn(u64) -> Box<dyn StatePolicy>)] = &[
            ("random", &f_rand),
            ("vmc-material", &f_vm),
            ("vmc-linear", &f_vl),
            ("vmc-mlp", &f_vmlp),
            ("pimc", &f_pimc),
        ];
        let rr = round_robin(names, &deck, &reg, 12, 4000);
        println!("MLP value-MC leaf tournament:\n{}", rr.format_table());
    }

    /// ReLU forward pass matches hand calculation and differs from Tanh on the
    /// same weights (confirming activation dispatch).
    #[test]
    fn relu_mlp_forward_matches_hand_calculation() {
        // 2 -> 3 -> 1, x = [1.0, -2.0]
        // Unit 0: 1*1 + 1*(-2) + 0.5 = -0.5 -> ReLU = 0.0
        // Unit 1: 2*1 + (-1)*(-2) - 1.0 = 3.0 -> ReLU = 3.0
        // Unit 2: -1*1 + 0*(-2) + 0.5 = -0.5 -> ReLU = 0.0
        // z2 = 0.5*0 + 0.25*3.0 + 1.0*0 + 0.25 = 1.0 -> sigmoid(1.0)
        // (Tanh gives z2 ≈ -0.194 -> sigmoid ≈ 0.452, a gap of ~0.28.)
        let w1 = vec![1.0, 1.0, 2.0, -1.0, -1.0, 0.0];
        let b1 = vec![0.5, -1.0, 0.5];
        let w2 = vec![0.5, 0.25, 1.0];
        let b2 = 0.25;
        let relu = MlpParams {
            d: 2, h: 3, activation: Activation::Relu,
            w1: w1.clone(), b1: b1.clone(), w2: w2.clone(), b2,
        };
        let tanh = MlpParams {
            d: 2, h: 3, activation: Activation::Tanh,
            w1, b1, w2, b2,
        };
        let x = [1.0, -2.0];
        let expected = sigmoid(1.0);
        assert!((relu.forward(&x) - expected).abs() < 1e-6);
        assert!((relu.forward(&x) - tanh.forward(&x)).abs() > 0.2);
    }

    /// `AWGT` v1 binary round-trip reproduces bit-identical evaluations and
    /// rejects malformed files (bad magic, truncated, trailing bytes, zero std,
    /// NaN weights).
    #[test]
    fn projected_mlp_binary_roundtrip_and_validation() {
        use arcana_core::engine::new_game;
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let (state, _y) = new_game(vec![deck.clone(), deck], &reg, 5);

        let orig = ProjectedMlpValue::random_dummy(128, Activation::Relu, 42);
        let bytes = orig.to_bytes();
        let loaded = ProjectedMlpValue::from_bytes(&bytes).expect("valid AWGT bytes");
        assert_eq!(loaded.params().activation, Activation::Relu);
        assert_eq!(loaded.params().h, 128);
        assert_eq!(orig.win_prob(&state, 0).to_bits(), loaded.win_prob(&state, 0).to_bits());
        assert_eq!(orig.value(&state, 1).to_bits(), loaded.value(&state, 1).to_bits());

        // Bad magic
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert!(ProjectedMlpValue::from_bytes(&bad).is_err());

        // Truncated
        assert!(ProjectedMlpValue::from_bytes(&bytes[..bytes.len() - 4]).is_err());

        // Trailing byte
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(ProjectedMlpValue::from_bytes(&extra).is_err());

        // Zero std (stds start right after 24-byte header + 123*4 means bytes)
        let mut zero_std = bytes.clone();
        let std0 = 24 + BASIC_E2_DIM_TWO_PLAYERS * 4;
        zero_std[std0..std0 + 4].copy_from_slice(&0.0f32.to_le_bytes());
        assert!(ProjectedMlpValue::from_bytes(&zero_std).is_err());

        // NaN weight
        let mut nan_w = bytes.clone();
        let last = nan_w.len() - 4;
        nan_w[last..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(ProjectedMlpValue::from_bytes(&nan_w).is_err());
    }

    /// Honesty guard (A2.3): `ProjectedMlpValue` is bit-identical across swaps
    /// of opponent hand vs library, either library's order, and an opponent's
    /// face-down permanent — whereas raw `MlpValue` leaks the opponent's hand
    /// and `ProjectedMlpValue` still responds to the mover's own hand.
    #[test]
    fn projected_mlp_is_blind_to_hidden_cards() {
        use arcana_core::engine::new_game;
        use arcana_core::objects::ObjectId;
        use arcana_core::zones::Zone;

        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let (s, _y) = new_game(vec![deck.clone(), deck], &reg, 5);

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

        let proj_mlp = ProjectedMlpValue::random_dummy(128, Activation::Relu, 7);
        let raw_mlp = MlpValue {
            encoder: BasicE2Encoder::for_two_players(),
            means: proj_mlp.means.clone(),
            stds: proj_mlp.stds.clone(),
            params: proj_mlp.params.clone(),
        };

        // 1. Opponent hand vs opponent library: raw leaks, projected is blind.
        let mut opp_hand = s.clone();
        let (land, spell) = land_and_spell(&s, Zone::Hand(1), Zone::Library(1));
        swap(&mut opp_hand, land, spell);
        assert_ne!(
            raw_mlp.value(&s, 0).to_bits(),
            raw_mlp.value(&opp_hand, 0).to_bits(),
            "control failed: raw MlpValue should see the opponent's hand"
        );
        assert_eq!(
            proj_mlp.value(&s, 0).to_bits(),
            proj_mlp.value(&opp_hand, 0).to_bits(),
            "ProjectedMlpValue leaked opponent's hand"
        );

        // 2. Both library orders: projected is blind.
        for p in [0u8, 1u8] {
            let mut lib_swap = s.clone();
            let lib = &s.player(p).library_top_to_bottom;
            let top = lib[0];
            let top_land = s.objects.get(top).unwrap().is_land();
            let other = *lib.iter().find(|&&id| s.objects.get(id).unwrap().is_land() != top_land).unwrap();
            swap(&mut lib_swap, top, other);
            assert_eq!(
                proj_mlp.value(&s, 0).to_bits(),
                proj_mlp.value(&lib_swap, 0).to_bits(),
                "ProjectedMlpValue leaked player {p}'s library order"
            );
        }

        // 3. Opponent face-down permanent: raw leaks, projected is blind.
        let (land, spell) = land_and_spell(&s, Zone::Library(1), Zone::Library(1));
        let mut fd_a = s.clone();
        fd_a.objects.set_zone(land, Zone::Battlefield);
        fd_a.objects.get_mut(land).unwrap().status.face_down = true;
        let mut fd_b = fd_a.clone();
        swap(&mut fd_b, land, spell);
        assert_ne!(raw_mlp.value(&fd_a, 0).to_bits(), raw_mlp.value(&fd_b, 0).to_bits());
        assert_eq!(proj_mlp.value(&fd_a, 0).to_bits(), proj_mlp.value(&fd_b, 0).to_bits());

        // 4. Mover's own hand: projected DOES respond (not vacuously blind).
        let mut own_hand = s.clone();
        let (land, spell) = land_and_spell(&s, Zone::Hand(0), Zone::Library(0));
        swap(&mut own_hand, land, spell);
        assert_ne!(
            proj_mlp.value(&s, 0).to_bits(),
            proj_mlp.value(&own_hand, 0).to_bits(),
            "ProjectedMlpValue must still see the mover's own hand"
        );
    }

    /// A2.4 guard: `AWGT` v2 round-trips `CreaturePtMode` (`Printed` and
    /// `Computed`), rejects unknown encoder codes, and binds the `Computed`
    /// encoder so `ProjectedMlpValue` responds to `+1/+1` counters on a `0/0`
    /// creature while `Printed` does not.
    #[test]
    fn awgt_v2_roundtrip_binds_computed_pt_encoder() {
        use arcana_core::objects::{Characteristics, GameObject};
        use arcana_core::types::{CounterKind, PtValue, TypeLine};
        use arcana_core::zones::Zone;

        let base = ProjectedMlpValue::random_dummy(16, Activation::Relu, 20261209);
        assert_eq!(base.pt_mode(), CreaturePtMode::Printed);
        // v1 bytes deserialize as Printed.
        let v1_bytes = base.to_bytes();
        let dec_v1 = ProjectedMlpValue::from_bytes(&v1_bytes).expect("v1 decode");
        assert_eq!(dec_v1.pt_mode(), CreaturePtMode::Printed);

        // v2 bytes for Printed round-trip as Printed.
        let v2_printed_bytes = base.to_bytes_v2();
        assert_eq!(v2_printed_bytes.len(), v1_bytes.len() + 4);
        let dec_v2_p = ProjectedMlpValue::from_bytes(&v2_printed_bytes).expect("v2 printed decode");
        assert_eq!(dec_v2_p.pt_mode(), CreaturePtMode::Printed);

        // v2 bytes for Computed round-trip as Computed.
        let comp = ProjectedMlpValue::new_with_pt_mode(
            base.means.clone(),
            base.stds.clone(),
            base.params.clone(),
            CreaturePtMode::Computed,
        )
        .expect("computed mlp");
        let v2_comp_bytes = comp.to_bytes();
        assert_eq!(v2_comp_bytes.len(), v1_bytes.len() + 4);
        let dec_v2_c = ProjectedMlpValue::from_bytes(&v2_comp_bytes).expect("v2 computed decode");
        assert_eq!(dec_v2_c.pt_mode(), CreaturePtMode::Computed);

        // Unknown encoder code must fail loudly.
        let mut bad = v2_comp_bytes.clone();
        bad[24..28].copy_from_slice(&99u32.to_le_bytes());
        assert!(ProjectedMlpValue::from_bytes(&bad).is_err());

        // Behavioral check: adding +1/+1 counters to a 0/0 creature changes
        // `dec_v2_c` (Computed) while leaving `dec_v2_p` (Printed) bit-identical.
        let mut s0 = GameState::new(2, 1);
        let mut ch = Characteristics::default();
        ch.types = TypeLine(TypeLine::CREATURE);
        ch.power = Some(PtValue::Fixed(0));
        ch.toughness = Some(PtValue::Fixed(0));
        s0.objects.insert(GameObject::new(1, 0, Zone::Battlefield, 0, ch));
        let mut s1 = s0.clone();
        s1.objects.get_mut(1).unwrap().add_counters(CounterKind::PlusOnePlusOne, 5);

        assert_eq!(
            dec_v2_p.win_prob(&s0, 0).to_bits(),
            dec_v2_p.win_prob(&s1, 0).to_bits(),
            "Printed leaf must be blind to +1/+1 counters on a 0/0"
        );
        assert_ne!(
            dec_v2_c.win_prob(&s0, 0).to_bits(),
            dec_v2_c.win_prob(&s1, 0).to_bits(),
            "Computed leaf must respond to +1/+1 counters on a 0/0"
        );

        // A2.5 guard: BasicE3 (`dim = 167`, `code = 3`) round-trips, responds to E3-only
        // planeswalker loyalty, rejects dim/code mismatch, and preserves hidden-info honesty.
        let d3 = BASIC_E3_DIM_TWO_PLAYERS;
        let mut w1_e3 = vec![0.0f32; 2 * d3];
        w1_e3[BASIC_E2_DIM_TWO_PLAYERS + 3] = 2.0; // player-0 total_loyalty
        w1_e3[d3 + 27] = 1.0; // player-0 computed total_power
        let e3_mlp = ProjectedMlpValue::new_with_encoder(
            vec![0.0; d3],
            vec![1.0; d3],
            MlpParams {
                d: d3,
                h: 2,
                activation: Activation::Relu,
                w1: w1_e3,
                b1: vec![0.0, 0.0],
                w2: vec![1.0, 1.0],
                b2: 0.0,
            },
            LeafEncoderKind::BasicE3,
        )
        .expect("e3 mlp");
        let e3_bytes = e3_mlp.to_bytes();
        assert_eq!(e3_bytes.len(), 28 + 4 * (2 * d3 + 2 * d3 + 4 + 1));
        let dec_e3 = ProjectedMlpValue::from_bytes(&e3_bytes).expect("e3 decode");
        assert_eq!(dec_e3.encoder_kind(), LeafEncoderKind::BasicE3);

        // Tamper encoder_code 3 -> 2 on 167-dim payload -> must fail dim/code mismatch.
        let mut bad_dim = e3_bytes.clone();
        bad_dim[24..28].copy_from_slice(&2u32.to_le_bytes());
        assert!(ProjectedMlpValue::from_bytes(&bad_dim).is_err());

        // Tamper encoder_code 2 -> 3 on 123-dim payload -> must fail dim/code mismatch.
        let mut bad_code = v2_comp_bytes.clone();
        bad_code[24..28].copy_from_slice(&3u32.to_le_bytes());
        assert!(ProjectedMlpValue::from_bytes(&bad_code).is_err());

        let mut pw0 = GameState::new(2, 1);
        let mut pw_ch = Characteristics::default();
        pw_ch.types = TypeLine(TypeLine::PLANESWALKER);
        pw0.objects.insert(GameObject::new(1, 0, Zone::Battlefield, 0, pw_ch));
        let mut pw1 = pw0.clone();
        pw1.objects.get_mut(1).unwrap().add_counters(CounterKind::Loyalty, 5);
        assert_ne!(
            dec_e3.win_prob(&pw0, 0).to_bits(),
            dec_e3.win_prob(&pw1, 0).to_bits(),
            "BasicE3 leaf must respond to planeswalker loyalty counters"
        );
    }

    /// Outcome-blind local timing pilot for A2.3 step 3 (Point 4): plays a
    /// shard of the 64-deck Pioneer field (`PILOT_SHARD=0/100`, 21 blocks = 84
    /// games by default) at an unused base seed (`PILOT_SEED=9999`), pitting a
    /// dummy `123 -> H -> 1` ReLU [`ProjectedMlpValue`] against `MaterialValue`
    /// inside sampled-state `ValueMcPolicy` (6/25/10). Prints per-block
    /// seconds, projected 2,016-block core-hours, and per-decision ms (mean,
    /// p50, p95) for both sides; never prints points at any registered seed.
    ///
    /// Run in release:
    /// `KAGGLE_DECKS=<dir> CORPUS_MANIFEST=docs/a2-field/manifest-PI.csv cargo test -p arcana-ai --release a23_step3_dummy_mlp_pilot -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn a23_step3_dummy_mlp_pilot() {
        use crate::deck_corpus::{decks_from_dir, field_decks, playable_decks};
        use crate::deckeval_runner::{gauntlet_pairs, play_block_with};
        use crate::information_set::DeckList;
        use crate::search::{MaterialValue, ValueMcPolicy};
        use arcana_core::actions::Action;
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::time::Instant;

        let base_seed: u64 = std::env::var("PILOT_SEED")
            .ok().and_then(|s| s.parse().ok()).unwrap_or(9999);
        assert!(
            ![1000u64, 2000, 3000, 4000, 20000, 21000, 22000, 23000, 24000, 25000, 26000, 27000, 28000, 29000, 30000, 31000].contains(&base_seed),
            "PILOT_SEED {base_seed} collides with a registered A2 seed"
        );
        let hidden: usize = std::env::var("PILOT_HIDDEN")
            .ok().and_then(|s| s.parse().ok()).unwrap_or(128);
        let encoder: LeafEncoderKind = match std::env::var("PILOT_ENCODER") {
            Err(std::env::VarError::NotPresent) => LeafEncoderKind::BasicE2Printed,
            Ok(s) => LeafEncoderKind::from_tag(&s).unwrap_or_else(|e| panic!("PILOT_ENCODER: {e}")),
            Err(e) => panic!("failed reading PILOT_ENCODER: {e}"),
        };
        let (k, n): (usize, usize) = std::env::var("PILOT_SHARD")
            .unwrap_or_else(|_| "0/200".into())
            .split_once('/')
            .map(|(a, b)| (a.parse().expect("PILOT_SHARD k"), b.parse().expect("PILOT_SHARD K")))
            .expect("PILOT_SHARD k/K");
        assert!(k < n && n > 0);

        let reg = arcana_cards::build_catalog();
        let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let loaded = decks_from_dir(&std::path::Path::new(&dir).join("PI"), "PI", &reg)
            .expect("read KAGGLE_DECKS/PI");
        let manifest_path = std::env::var("CORPUS_MANIFEST")
            .unwrap_or_else(|_| "docs/a2-field/manifest-PI.csv".into());
        let manifest = std::fs::read_to_string(&manifest_path).expect("read CORPUS_MANIFEST");
        let decks = field_decks(playable_decks(&loaded, 60, 60), &manifest)
            .unwrap_or_else(|why| panic!("the manifest's field cannot be played: {why}"));

        let mlp = ProjectedMlpValue::random_dummy_with_encoder(hidden, Activation::Relu, encoder, 20261208);

        struct TimedPolicy {
            inner: Box<dyn StatePolicy>,
            us: Rc<RefCell<Vec<u64>>>,
        }
        impl StatePolicy for TimedPolicy {
            fn choose(&mut self, state: &GameState, registry: &CardRegistry,
                      decider: PlayerId, legal: &[Action]) -> Action {
                let t = Instant::now();
                let a = self.inner.choose(state, registry, decider, legal);
                self.us.borrow_mut().push(t.elapsed().as_micros() as u64);
                a
            }
        }

        let us_learned = Rc::new(RefCell::new(Vec::<u64>::new()));
        let us_material = Rc::new(RefCell::new(Vec::<u64>::new()));
        let pairs = gauntlet_pairs(decks.len());
        let selected: Vec<(usize, (usize, usize))> = pairs
            .into_iter()
            .enumerate()
            .filter(|(p, _)| p % n == k)
            .collect();

        println!();
        println!(
            "pilot_cfg,encoder={},hidden={hidden},act=relu,mode=sampled,budget=6/25/10,seed={base_seed},shard={k}/{n},blocks={}",
            encoder.short_tag(),
            selected.len()
        );

        let mut block_secs = Vec::with_capacity(selected.len());
        let t_all = Instant::now();
        for (p, (i, j)) in &selected {
            let mlp_c = mlp.clone();
            let ul = Rc::clone(&us_learned);
            let um = Rc::clone(&us_material);
            let pilot_a = move |s: u64, seat_decks: Vec<DeckList>| -> Box<dyn StatePolicy> {
                Box::new(TimedPolicy {
                    inner: Box::new(ValueMcPolicy::sampled_with_budget(
                        Box::new(mlp_c.clone()), s, 6, 25, 10, seat_decks,
                    )),
                    us: Rc::clone(&ul),
                })
            };
            let pilot_b = move |s: u64, seat_decks: Vec<DeckList>| -> Box<dyn StatePolicy> {
                Box::new(TimedPolicy {
                    inner: Box::new(ValueMcPolicy::sampled_with_budget(
                        Box::new(MaterialValue), s, 6, 25, 10, seat_decks,
                    )),
                    us: Rc::clone(&um),
                })
            };
            let tb = Instant::now();
            let _pts = play_block_with(&decks, &reg, base_seed, 4000, *i, *j, 0, &pilot_a, &pilot_b);
            let secs = tb.elapsed().as_secs_f64();
            block_secs.push(secs);
            println!("pilot_block,{p},{i},{j},{secs:.3}");
        }
        let total_secs = t_all.elapsed().as_secs_f64();
        let mean_block = block_secs.iter().sum::<f64>() / block_secs.len().max(1) as f64;
        let max_block = block_secs.iter().copied().fold(0.0f64, f64::max);
        let proj_core_hours = mean_block * 2016.0 / 3600.0;

        let summarize_ms = |v: &mut Vec<u64>| -> (usize, f64, f64, f64) {
            if v.is_empty() {
                return (0, 0.0, 0.0, 0.0);
            }
            v.sort_unstable();
            let mean = v.iter().sum::<u64>() as f64 / v.len() as f64 / 1000.0;
            let p50 = v[v.len() / 2] as f64 / 1000.0;
            let p95 = v[(v.len() * 95) / 100] as f64 / 1000.0;
            (v.len(), mean, p50, p95)
        };
        let (nl, ml, p50l, p95l) = summarize_ms(&mut us_learned.borrow_mut());
        let (nm, mm, p50m, p95m) = summarize_ms(&mut us_material.borrow_mut());
        println!(
            "pilot_summary,blocks={},total_s={total_secs:.2},mean_block_s={mean_block:.2},max_block_s={max_block:.2},est_2016_core_hours={proj_core_hours:.2},est_16t_wall_hours={:.2}",
            block_secs.len(),
            proj_core_hours / 16.0
        );
        println!(
            "pilot_decisions,learned_n={nl},learned_mean_ms={ml:.3},learned_p50_ms={p50l:.3},learned_p95_ms={p95l:.3},material_n={nm},material_mean_ms={mm:.3},material_p50_ms={p50m:.3},material_p95_ms={p95m:.3},ratio={:.2}",
            if mm > 0.0 { ml / mm } else { 0.0 }
        );
    }

    /// PyTorch↔Rust forward-pass parity check: loads `mlp.awgt`, `linear.awgt`,
    /// `inputs.f32` (`(N, 123)`), `expected_mlp.f32` (`(N,)`), and
    /// `expected_linear.f32` (`(N,)`) produced by
    /// `arcana-ai/scripts/a2_3_train.py parity-fixture --out <PARITY_DIR>`,
    /// and asserts max absolute difference `< 1e-5` on every input.
    #[test]
    #[ignore]
    fn awgt_parity_with_pytorch_fixture() {
        use crate::learn::ProjectedLinearValue;
        use std::path::PathBuf;

        let dir = PathBuf::from(std::env::var("PARITY_DIR").expect("set PARITY_DIR"));
        let mlp = ProjectedMlpValue::from_file(dir.join("mlp.awgt")).expect("load mlp.awgt");
        let lin = ProjectedLinearValue::from_file(dir.join("linear.awgt")).expect("load linear.awgt");
        assert_eq!(mlp.pt_mode(), CreaturePtMode::Printed);
        assert_eq!(lin.pt_mode(), CreaturePtMode::Printed);

        let mlp_v2_path = dir.join("mlp_v2_computed.awgt");
        let lin_v2_path = dir.join("linear_v2_computed.awgt");
        let mlp_v2 = mlp_v2_path.is_file().then(|| {
            let m = ProjectedMlpValue::from_file(&mlp_v2_path).expect("load mlp_v2_computed.awgt");
            assert_eq!(m.pt_mode(), CreaturePtMode::Computed);
            m
        });
        let lin_v2 = lin_v2_path.is_file().then(|| {
            let l = ProjectedLinearValue::from_file(&lin_v2_path).expect("load linear_v2_computed.awgt");
            assert_eq!(l.pt_mode(), CreaturePtMode::Computed);
            l
        });

        let read_f32s = |name: &str| -> Vec<f32> {
            let bytes = std::fs::read(dir.join(name)).expect(name);
            assert_eq!(bytes.len() % 4, 0);
            bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
        };
        let inputs = read_f32s("inputs.f32");
        let exp_mlp = read_f32s("expected_mlp.f32");
        let exp_lin = read_f32s("expected_linear.f32");
        let n = exp_mlp.len();
        assert_eq!(exp_lin.len(), n);
        assert_eq!(inputs.len(), n * BASIC_E2_DIM_TWO_PLAYERS);

        let mut max_mlp = 0.0f32;
        let mut max_lin = 0.0f32;
        for i in 0..n {
            let x = &inputs[i * BASIC_E2_DIM_TWO_PLAYERS..(i + 1) * BASIC_E2_DIM_TWO_PLAYERS];
            let gm = mlp.win_prob_from_raw_features(x);
            let gl = lin.win_prob_from_raw_features(x);
            max_mlp = max_mlp.max((gm - exp_mlp[i]).abs());
            max_lin = max_lin.max((gl - exp_lin[i]).abs());
            if let Some(ref m2) = mlp_v2 {
                assert_eq!(m2.win_prob_from_raw_features(x).to_bits(), gm.to_bits());
            }
            if let Some(ref l2) = lin_v2 {
                assert_eq!(l2.win_prob_from_raw_features(x).to_bits(), gl.to_bits());
            }
        }
        println!("parity: n={n} max_mlp_diff={max_mlp:.3e} max_lin_diff={max_lin:.3e} v2_checked={}", mlp_v2.is_some());
        assert!(max_mlp < 1e-5, "MLP parity diff too large: {max_mlp}");
        assert!(max_lin < 1e-5, "Linear parity diff too large: {max_lin}");

        // Optional A2.5 BasicE3 parity check (dim=167, encoder_code=3).
        let mlp_e3_path = dir.join("mlp_v2_basic_e3.awgt");
        let lin_e3_path = dir.join("linear_v2_basic_e3.awgt");
        if mlp_e3_path.is_file() && lin_e3_path.is_file() {
            let mlp_e3 = ProjectedMlpValue::from_file(&mlp_e3_path).expect("load mlp_v2_basic_e3.awgt");
            let lin_e3 = ProjectedLinearValue::from_file(&lin_e3_path).expect("load linear_v2_basic_e3.awgt");
            assert_eq!(mlp_e3.encoder_kind(), LeafEncoderKind::BasicE3);
            assert_eq!(lin_e3.encoder_kind(), LeafEncoderKind::BasicE3);
            let inputs_e3 = read_f32s("inputs_e3.f32");
            let exp_mlp_e3 = read_f32s("expected_mlp_e3.f32");
            let exp_lin_e3 = read_f32s("expected_linear_e3.f32");
            let n3 = exp_mlp_e3.len();
            assert_eq!(exp_lin_e3.len(), n3);
            assert_eq!(inputs_e3.len(), n3 * BASIC_E3_DIM_TWO_PLAYERS);
            let mut max_m3 = 0.0f32;
            let mut max_l3 = 0.0f32;
            for i in 0..n3 {
                let x = &inputs_e3[i * BASIC_E3_DIM_TWO_PLAYERS..(i + 1) * BASIC_E3_DIM_TWO_PLAYERS];
                max_m3 = max_m3.max((mlp_e3.win_prob_from_raw_features(x) - exp_mlp_e3[i]).abs());
                max_l3 = max_l3.max((lin_e3.win_prob_from_raw_features(x) - exp_lin_e3[i]).abs());
            }
            println!("parity_e3: n={n3} max_mlp_diff={max_m3:.3e} max_lin_diff={max_l3:.3e}");
            assert!(max_m3 < 1e-5, "BasicE3 MLP parity diff too large: {max_m3}");
            assert!(max_l3 < 1e-5, "BasicE3 Linear parity diff too large: {max_l3}");
        }
    }

    /// Guard for A2.3 step 2 (Blocker 4): `pimc_candidate_subset` returns the
    /// exact candidates, in exact order, that `PimcPolicy::score_actions`
    /// evaluates, and `ValueMcPolicy::score_fixed_candidates` scores that exact
    /// list without reshuffling.
    #[test]
    fn pimc_candidate_subset_matches_pimc_score_actions_order() {
        use crate::search::{pimc_candidate_subset, MaterialValue, PimcPolicy, RandomStatePolicy, ValueMcPolicy};
        use arcana_core::engine::{new_game, step, EngineYield};

        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];
        let (mut state, mut yld) = new_game(decks.clone(), &reg, 17);
        let mut rp = RandomStatePolicy::new(19);
        let mut checked = 0usize;
        for _ in 0..120 {
            let EngineYield::PendingDecision { player, legal_actions, .. } = yld else { break };
            if legal_actions.len() > 1 {
                let cands = pimc_candidate_subset(&state, &reg, player, &legal_actions, 10);
                let mut pimc = PimcPolicy::with_budget(99, decks.clone(), 2, 10, 10);
                let scored = pimc.score_actions(&state, &reg, player, &legal_actions);
                assert_eq!(cands.len(), scored.len());
                for (c, s) in cands.iter().zip(&scored) {
                    assert_eq!(c.plan, s.plan, "candidate plan order diverged from PIMC");
                }
                let mut vmc = ValueMcPolicy::sampled_with_budget(Box::new(MaterialValue), 77, 2, 10, 10, decks.clone());
                let scores = vmc.score_fixed_candidates(&state, &reg, player, &legal_actions, &cands);
                assert_eq!(scores.len(), cands.len());
                assert!(scores.iter().all(|v| v.is_finite()));
                checked += 1;
                if checked >= 5 {
                    break;
                }
            }
            let a = rp.choose(&state, &reg, player, &legal_actions);
            (state, yld) = step(state, a, &reg);
        }
        assert!(checked >= 3, "expected at least 3 multi-action decisions");
    }

    /// A2.3 step-3 production head-to-head block shard runner (Blocker 5):
    /// pits `ProjectedMlpValue::from_file(A23_MODEL)` (`vmc-learned`) against
    /// `MaterialValue` (`vmc-material`), both `6/25/10` in sampled-state mode,
    /// over `A23_BLOCKS_PER_PAIR` blocks (registered: `2`) for every pair with
    /// `pair_idx % K == k` (`A23_SHARD=k/K`) on the pinned 64-deck PI field at
    /// `A23_BASE_SEED` (registered: `24000`).
    ///
    /// Emits `config`, `deck`, `block`, and `timing` rows consumed by
    /// `arcana-ai/scripts/a2_3_h2h_summary.py`.
    #[test]
    #[ignore]
    fn a23_step3_h2h_shard() {
        use crate::deck_corpus::{decks_from_dir, field_decks, playable_decks};
        use crate::deckeval_runner::{gauntlet_pairs, play_block_with};
        use crate::information_set::DeckList;
        use crate::search::{MaterialValue, ValueMcPolicy};
        use arcana_core::actions::Action;
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::time::Instant;

        let model_path = std::env::var("A23_MODEL").expect("set A23_MODEL to .awgt path");
        let base_seed: u64 = match std::env::var("A23_BASE_SEED") {
            Err(std::env::VarError::NotPresent) => 24000,
            Ok(s) => s.parse().unwrap_or_else(|_| panic!("A23_BASE_SEED={s:?} is not a valid u64")),
            Err(e) => panic!("failed reading A23_BASE_SEED: {e}"),
        };
        let blocks_per_pair: u32 = match std::env::var("A23_BLOCKS_PER_PAIR") {
            Err(std::env::VarError::NotPresent) => 2,
            Ok(s) => s.parse().unwrap_or_else(|_| panic!("A23_BLOCKS_PER_PAIR={s:?} is not a valid u32")),
            Err(e) => panic!("failed reading A23_BLOCKS_PER_PAIR: {e}"),
        };
        assert!(blocks_per_pair >= 1, "A23_BLOCKS_PER_PAIR must be >= 1");
        let expect_encoder: Option<LeafEncoderKind> = match std::env::var("A23_EXPECT_ENCODER") {
            Err(std::env::VarError::NotPresent) => None,
            Ok(s) => Some(LeafEncoderKind::from_tag(&s).unwrap_or_else(|e| panic!("A23_EXPECT_ENCODER: {e}"))),
            Err(e) => panic!("failed reading A23_EXPECT_ENCODER: {e}"),
        };
        let expect_model_sha: Option<String> = match std::env::var("A23_EXPECT_MODEL_SHA") {
            Err(std::env::VarError::NotPresent) => None,
            Ok(s) => {
                let t = s.trim().to_ascii_lowercase();
                assert!(
                    t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()),
                    "A23_EXPECT_MODEL_SHA must be 64 hex chars, got {s:?}"
                );
                Some(t)
            }
            Err(e) => panic!("failed reading A23_EXPECT_MODEL_SHA: {e}"),
        };
        let (k, n): (usize, usize) = std::env::var("A23_SHARD")
            .expect("set A23_SHARD to k/K")
            .split_once('/')
            .map(|(a, b)| (a.parse().expect("A23_SHARD k"), b.parse().expect("A23_SHARD K")))
            .expect("A23_SHARD k/K");
        assert!(k < n && n > 0);

        let reg = arcana_cards::build_catalog();
        let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let loaded = decks_from_dir(&std::path::Path::new(&dir).join("PI"), "PI", &reg)
            .expect("read KAGGLE_DECKS/PI");
        let manifest_path = std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST");
        let manifest = std::fs::read_to_string(&manifest_path).expect("read CORPUS_MANIFEST");
        let decks = field_decks(playable_decks(&loaded, 60, 60), &manifest)
            .unwrap_or_else(|why| panic!("the manifest's field cannot be played: {why}"));

        let model_bytes = std::fs::read(&model_path).expect("read A23_MODEL");
        let model_sha = crate::corpus_export::sha256_bytes_hex(&model_bytes);
        if let Some(ref exp_sha) = expect_model_sha {
            assert_eq!(
                &model_sha, exp_sha,
                "A23_MODEL sha256 {model_sha} != A23_EXPECT_MODEL_SHA {exp_sha}"
            );
        }
        let mlp = ProjectedMlpValue::from_bytes(&model_bytes).expect("load A23_MODEL");
        if let Some(exp) = expect_encoder {
            assert_eq!(
                mlp.encoder_kind(),
                exp,
                "A23_MODEL encoder {:?} != A23_EXPECT_ENCODER {:?}",
                mlp.encoder_kind(),
                exp
            );
        }
        let act_name = match mlp.params().activation {
            Activation::Tanh => "tanh",
            Activation::Relu => "relu",
        };
        let enc_name = mlp.encoder_kind().short_tag();

        struct TimedPolicy {
            inner: Box<dyn StatePolicy>,
            us: Rc<RefCell<Vec<u64>>>,
        }
        impl StatePolicy for TimedPolicy {
            fn choose(&mut self, state: &GameState, registry: &CardRegistry,
                      decider: PlayerId, legal: &[Action]) -> Action {
                let t = Instant::now();
                let a = self.inner.choose(state, registry, decider, legal);
                self.us.borrow_mut().push(t.elapsed().as_micros() as u64);
                a
            }
        }

        let fmt_pt = |p: f32| -> &'static str {
            if p == 1.0 { "1" } else if p == 0.5 { "0.5" } else { "0" }
        };
        let quantiles = |v: &mut Vec<u64>| -> (usize, u64, u64, u64) {
            if v.is_empty() {
                return (0, 0, 0, 0);
            }
            v.sort_unstable();
            let sum: u64 = v.iter().sum();
            (v.len(), sum, v[v.len() / 2], v[(v.len() * 95) / 100])
        };

        // Blank line first so libtest's `test ... ` prefix never glues onto config.
        println!();
        println!(
            "config,a23_h2h,hidden={},act={act_name},encoder={enc_name},model_sha={model_sha},vmc=6/25/10,mode=sampled,blocks_per_pair={blocks_per_pair},base_seed={base_seed},{k}/{n}",
            mlp.params().h
        );
        for (idx, d) in decks.iter().enumerate() {
            println!("deck,{idx},{}", d.name);
        }

        for (p, (i, j)) in gauntlet_pairs(decks.len()).into_iter().enumerate() {
            if p % n != k {
                continue;
            }
            for d in 0..blocks_per_pair {
                let ul = Rc::new(RefCell::new(Vec::<u64>::new()));
                let um = Rc::new(RefCell::new(Vec::<u64>::new()));
                let mlp_c = mlp.clone();
                let ul_c = Rc::clone(&ul);
                let um_c = Rc::clone(&um);
                let pilot_a = move |s: u64, seat_decks: Vec<DeckList>| -> Box<dyn StatePolicy> {
                    Box::new(TimedPolicy {
                        inner: Box::new(ValueMcPolicy::sampled_with_budget(
                            Box::new(mlp_c.clone()), s, 6, 25, 10, seat_decks,
                        )),
                        us: Rc::clone(&ul_c),
                    })
                };
                let pilot_b = move |s: u64, seat_decks: Vec<DeckList>| -> Box<dyn StatePolicy> {
                    Box::new(TimedPolicy {
                        inner: Box::new(ValueMcPolicy::sampled_with_budget(
                            Box::new(MaterialValue), s, 6, 25, 10, seat_decks,
                        )),
                        us: Rc::clone(&um_c),
                    })
                };
                let t = Instant::now();
                let [g1, g2, g3, g4] = play_block_with(&decks, &reg, base_seed, 4000, i, j, d, &pilot_a, &pilot_b);
                let secs = t.elapsed().as_secs_f64();
                println!(
                    "block,{i},{j},{d},{},{},{},{},{secs:.3}",
                    fmt_pt(g1), fmt_pt(g2), fmt_pt(g3), fmt_pt(g4)
                );
                let (ln, lsum, lp50, lp95) = quantiles(&mut ul.borrow_mut());
                let (mn, msum, mp50, mp95) = quantiles(&mut um.borrow_mut());
                println!("timing,{i},{j},{d},{ln},{lsum},{lp50},{lp95},{mn},{msum},{mp50},{mp95}");
            }
        }
    }
}
