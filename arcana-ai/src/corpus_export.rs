// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A2.3 teacher-corpus feature exporter (Rust → flat binary memmap for PyTorch).
//!
//! Reads the tab-separated shards emitted by `search::teacher_corpus` (`game`,
//! `lab`, `end` rows), replays each game deterministically from its seed and
//! recorded action indices, validates every `lab` row against the replayed
//! engine state, samples every `lab_stride`-th labeled state within each game
//! (registered default: 4, i.e., 1-in-4), projects the state to **both**
//! players' views via [`crate::information_set::project`], encodes 123
//! perspective-relative floats with [`BasicE2Encoder::encode_into`], and writes
//! flat little-endian binary arrays:
//!
//! - `X.f32`          — `(N, 123)` little-endian `f32`
//! - `y.f32`          — `(N,)` little-endian `f32` in `[0, 1]`
//!                      (mover `(v + 1) / 2`, opponent `(1 - v) / 2`)
//! - `game_idx.u32`   — `(N,)` little-endian `u32` index into `games.tsv`
//! - `is_mover.u8`    — `(N,)` `u8` (`1` = mover, `0` = opponent)
//! - `perspective.u8` — `(N,)` `u8` (`0` = seat 0, `1` = seat 1)
//! - `games.tsv`      — header + one row per exported game:
//!                      `game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows`
//!
//! Every exported feature vector passes through `information_set::project`,
//! enforcing A2.3's honesty invariant structurally before any data reaches
//! Python.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use arcana_core::engine::{new_game, step, EngineYield};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameResult;
use arcana_core::types::{CardId, PlayerId, SmallString};

use crate::information_set::project;
use crate::observation::{
    collect_visible_card_tokens, encode_e3_extras_into, CreaturePtMode, LeafEncoderKind,
    BASIC_E3_DIM_TWO_PLAYERS, BASIC_E3_EXTRA_DIM_TWO_PLAYERS, VISIBLE_ID_ZONES,
};

/// Metadata for a single parsed `game` row.
#[derive(Clone, Debug)]
struct ParsedGame {
    key: String,
    set: String,
    pair_or_deck: usize,
    rep: u64,
    seats: [usize; 2],
    engine_seed: u64,
    /// `None` for legacy PIMC shards; `Some(None)` for pure selfplay (`burst_start=-`);
    /// `Some(Some(d))` for burst-eligible selfplay (`burst_start=<d>`).
    burst_start: Option<Option<usize>>,
}

/// Metadata for a single parsed `lab` row.
#[derive(Clone, Debug)]
struct ParsedLab {
    decision_idx: usize,
    player: PlayerId,
    turn: u32,
    legal_len: usize,
    best_score: f32,
    burst_phase: Option<u8>,
    has_vsearch: Option<u8>,
}

/// Summary returned by [`export_corpus_files`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportStats {
    pub games: u64,
    pub total_labs: u64,
    pub sampled_labs: u64,
    pub rows: u64,
}

/// Parse a `teacher_corpus.rs` game key (`field:<pair>:<rep>` or
/// `capsule:<deck>:<rep>`).
fn parse_game_key(key: &str) -> Result<(String, usize, u64), String> {
    let mut parts = key.split(':');
    let set = parts.next().ok_or_else(|| format!("malformed game key {key:?}"))?;
    let idx: usize = parts
        .next()
        .ok_or_else(|| format!("malformed game key {key:?}"))?
        .parse()
        .map_err(|_| format!("bad pair/deck index in key {key:?}"))?;
    let rep: u64 = parts
        .next()
        .ok_or_else(|| format!("malformed game key {key:?}"))?
        .parse()
        .map_err(|_| format!("bad rep in key {key:?}"))?;
    if parts.next().is_some() {
        return Err(format!("extra fields in game key {key:?}"));
    }
    Ok((set.to_string(), idx, rep))
}

/// Compute FIPS 180-4 SHA-256 of a byte reader, returning 64 lowercase hex chars.
fn sha256_reader_hex(mut r: impl Read) -> std::io::Result<String> {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let compress = |h: &mut [u32; 8], block: &[u8; 64]| {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[4 * i],
                block[4 * i + 1],
                block[4 * i + 2],
                block[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    };

    let mut total_bytes = 0u64;
    let mut pending = [0u8; 64];
    let mut pending_len = 0usize;
    let mut chunk = [0u8; 65536];
    loop {
        let n = r.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        total_bytes = total_bytes.checked_add(n as u64).expect("file length overflow");
        let mut offset = 0usize;
        if pending_len > 0 {
            let take = (64 - pending_len).min(n);
            pending[pending_len..pending_len + take].copy_from_slice(&chunk[..take]);
            pending_len += take;
            offset += take;
            if pending_len == 64 {
                compress(&mut h, &pending);
                pending_len = 0;
            }
        }
        while offset + 64 <= n {
            let block: &[u8; 64] = chunk[offset..offset + 64].try_into().unwrap();
            compress(&mut h, block);
            offset += 64;
        }
        if offset < n {
            let rem = n - offset;
            pending[..rem].copy_from_slice(&chunk[offset..n]);
            pending_len = rem;
        }
    }

    pending[pending_len] = 0x80;
    pending_len += 1;
    if pending_len > 56 {
        pending[pending_len..64].fill(0);
        compress(&mut h, &pending);
        pending.fill(0);
    } else {
        pending[pending_len..56].fill(0);
    }
    pending[56..64].copy_from_slice(&(total_bytes * 8).to_be_bytes());
    compress(&mut h, &pending);

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(hex, "{word:08x}");
    }
    Ok(hex)
}

/// Compute lowercase hex SHA-256 of an in-memory byte slice.
pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    sha256_reader_hex(std::io::Cursor::new(bytes)).expect("in-memory sha256 read")
}

/// Compute lowercase hex SHA-256 of `path`.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    sha256_reader_hex(f).map_err(|e| format!("hash {}: {e}", path.display()))
}

/// List all `*.tsv` shards in `dir` (sorted lexicographically), ignoring sidecar
/// `.err` / `.tsv.ok` files, verifying that no orphan `*.err` lacks a matching
/// `*.tsv`, and verifying that every `*.tsv` has a `<file>.ok` sidecar whose
/// trimmed 64-hex-char SHA-256 matches the shard bytes.
pub fn list_verified_tsv_shards(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut tsvs = Vec::new();
    let mut err_stems: Vec<OsString> = Vec::new();
    let mut tsv_stems: HashSet<OsString> = HashSet::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        match path.extension().and_then(|s| s.to_str()) {
            Some("tsv") => {
                if let Some(stem) = path.file_stem() {
                    tsv_stems.insert(stem.to_os_string());
                }
                tsvs.push(path);
            }
            Some("err") => {
                if let Some(stem) = path.file_stem() {
                    err_stems.push(stem.to_os_string());
                }
            }
            _ => {}
        }
    }
    tsvs.sort();
    if tsvs.is_empty() {
        return Err(format!("no .tsv shard files found in {}", dir.display()));
    }
    for stem in err_stems {
        if !tsv_stems.contains(&stem) {
            return Err(format!(
                "{}: orphan sidecar {}.err without matching .tsv",
                dir.display(),
                stem.to_string_lossy()
            ));
        }
    }
    for tsv in &tsvs {
        let mut ok_os = tsv.as_os_str().to_os_string();
        ok_os.push(".ok");
        let ok_path = PathBuf::from(ok_os);
        let ok_text = std::fs::read_to_string(&ok_path)
            .map_err(|e| format!("missing/unreadable sidecar {}: {e}", ok_path.display()))?;
        let expected = ok_text.trim();
        if expected.len() != 64 || !expected.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(format!(
                "{}: invalid sha256 in sidecar ({expected:?})",
                ok_path.display()
            ));
        }
        let actual = sha256_file_hex(tsv)?;
        if actual != expected {
            return Err(format!(
                "{}: sha256 mismatch (file {actual} != {} {expected})",
                tsv.display(),
                ok_path.display()
            ));
        }
    }
    Ok(tsvs)
}

/// Parse a `cfg` row's `base <N>` token, if present.
pub(crate) fn parse_cfg_base(fields: &[&str]) -> Option<u64> {
    fields
        .iter()
        .find_map(|tok| tok.strip_prefix("base ").and_then(|s| s.parse::<u64>().ok()))
}

/// Parse a `cfg` row's `pimc <budget>` token, if present.
fn parse_cfg_pimc<'a>(fields: &[&'a str]) -> Option<&'a str> {
    fields.iter().copied().find(|tok| tok.starts_with("pimc "))
}

/// Parse a `cfg` row's `model_sha <64hex>` token, if present.
fn parse_cfg_model_sha<'a>(fields: &[&'a str]) -> Option<&'a str> {
    fields.iter().find_map(|tok| tok.strip_prefix("model_sha "))
}

/// Parse a `cfg` row's `burst ...` token, if present.
fn parse_cfg_burst<'a>(fields: &[&'a str]) -> Option<&'a str> {
    fields.iter().copied().find(|tok| tok.starts_with("burst "))
}

/// Extract `len=<L>` from a `burst rep>=.../len=<L>/max=<M>` token, or `None` for `burst none`.
fn parse_cfg_burst_len(tok: &str) -> Result<Option<usize>, String> {
    if tok == "burst none" {
        return Ok(None);
    }
    let body = tok
        .strip_prefix("burst ")
        .ok_or_else(|| format!("malformed burst cfg token {tok:?}"))?;
    for part in body.split('/') {
        if let Some(len_s) = part.strip_prefix("len=") {
            let len: usize = len_s
                .parse()
                .map_err(|_| format!("bad burst len in {tok:?}"))?;
            if len == 0 {
                return Err(format!("burst len must be >= 1 in {tok:?}"));
            }
            return Ok(Some(len));
        }
    }
    Err(format!("missing len= in burst cfg token {tok:?}"))
}

/// Parse optional `burst_start=<d|->` field on a `game` row.
fn parse_game_burst_start(tok: &str) -> Result<Option<usize>, String> {
    let val = tok
        .strip_prefix("burst_start=")
        .ok_or_else(|| format!("expected burst_start=<d|->, got {tok:?}"))?;
    if val == "-" {
        Ok(None)
    } else {
        val.parse::<usize>()
            .map(Some)
            .map_err(|_| format!("bad burst_start value in {tok:?}"))
    }
}

/// Parse optional self-play `vsearch=<0|1>;phase=<0..=4>` metadata in `lab` col 8.
fn parse_lab_selfplay_meta(tok: &str) -> Result<Option<(u8, u8)>, String> {
    if !tok.starts_with("vsearch=") {
        return Ok(None);
    }
    let mut parts = tok.split(';');
    let vs_s = parts
        .next()
        .and_then(|s| s.strip_prefix("vsearch="))
        .ok_or_else(|| format!("malformed selfplay lab meta {tok:?}"))?;
    let ph_s = parts
        .next()
        .and_then(|s| s.strip_prefix("phase="))
        .ok_or_else(|| format!("malformed selfplay lab meta {tok:?}"))?;
    if parts.next().is_some() {
        return Err(format!("extra fields in selfplay lab meta {tok:?}"));
    }
    let vs: u8 = vs_s.parse().map_err(|_| format!("bad vsearch in {tok:?}"))?;
    let ph: u8 = ph_s.parse().map_err(|_| format!("bad phase in {tok:?}"))?;
    if vs > 1 || ph > 4 {
        return Err(format!("out-of-range selfplay lab meta vsearch={vs} phase={ph}"));
    }
    Ok(Some((vs, ph)))
}

pub(crate) type WaveKey = (String, String, u64);

fn gcd_usize(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// Tracks wave-level completeness (`shard k/K` and `games G`) across all shards
/// read from one or more corpus wave directories, supporting disjoint sub-shard
/// retries where a killed shard `k/K` is replaced by `m` sub-shards
/// `(k + K*j)/(K*m)` for `j = 0..m`.
#[derive(Default)]
pub(crate) struct WaveTracker {
    /// `(set_name, reps_tok, expected_games)` -> `(seen_(k, K)_pairs, completed_games)`
    waves: HashMap<WaveKey, (HashSet<(usize, usize)>, u64)>,
}

impl WaveTracker {
    /// Record one file's `cfg` header if it carries `shard k/K` / `games G` tokens.
    /// Returns the wave key so the caller can add the file's completed game count.
    pub(crate) fn record_cfg(
        &mut self,
        path: &Path,
        lineno: usize,
        fields: &[&str],
    ) -> Result<Option<WaveKey>, String> {
        let shard_tok = fields.iter().copied().find(|t| t.starts_with("shard "));
        let games_tok = fields.iter().copied().find(|t| t.starts_with("games "));
        match (shard_tok, games_tok) {
            (None, None) => Ok(None),
            (Some(_), None) | (None, Some(_)) => Err(format!(
                "{}:{}: cfg row has partial completeness header",
                path.display(),
                lineno
            )),
            (Some(st), Some(gt)) => {
                let frac = st.strip_prefix("shard ").unwrap();
                let (k_s, total_s) = frac.split_once('/').ok_or_else(|| {
                    format!("{}:{}: malformed shard token {st:?}", path.display(), lineno)
                })?;
                let k: usize = k_s
                    .parse()
                    .map_err(|_| format!("{}:{}: bad shard index in {st:?}", path.display(), lineno))?;
                let total: usize = total_s
                    .parse()
                    .map_err(|_| format!("{}:{}: bad shard total in {st:?}", path.display(), lineno))?;
                let expected_games: u64 = gt
                    .strip_prefix("games ")
                    .unwrap()
                    .parse()
                    .map_err(|_| format!("{}:{}: bad games count in {gt:?}", path.display(), lineno))?;
                if total == 0 || k >= total {
                    return Err(format!(
                        "{}:{}: shard index {k} out of range 0..{total}",
                        path.display(),
                        lineno
                    ));
                }
                let set_name = fields.get(2).copied().unwrap_or("").to_string();
                let reps_tok = fields
                    .iter()
                    .copied()
                    .find(|t| t.starts_with("reps "))
                    .unwrap_or("")
                    .to_string();
                let key = (set_name, reps_tok, expected_games);
                let entry = self.waves.entry(key.clone()).or_default();
                if !entry.0.insert((k, total)) {
                    return Err(format!(
                        "{}:{}: duplicate shard index {k}/{total}",
                        path.display(),
                        lineno
                    ));
                }
                Ok(Some(key))
            }
        }
    }

    pub(crate) fn add_games(&mut self, key: &WaveKey, n: u64) {
        if let Some(entry) = self.waves.get_mut(key) {
            entry.1 += n;
        }
    }

    /// Assert every recorded wave partitions all residue classes `0..lcm(K)` without
    /// gaps or overlaps and contains exactly `G` completed games.
    pub(crate) fn verify_complete(&self) -> Result<(), String> {
        for ((set_name, reps, expected_games), (seen, got_games)) in &self.waves {
            let mut lcm: usize = 1;
            for &(_, total) in seen {
                let g = gcd_usize(lcm, total);
                lcm = (lcm / g)
                    .checked_mul(total)
                    .filter(|&v| v <= 1_000_000)
                    .ok_or_else(|| {
                        format!("incompatible shard denominators in wave ({set_name} {reps})")
                    })?;
            }
            let mut covered = vec![false; lcm];
            let mut covered_count = 0usize;
            for &(k, total) in seen {
                let mut r = k;
                while r < lcm {
                    if covered[r] {
                        return Err(format!(
                            "overlapping shard coverage in wave ({set_name} {reps}): residue {r}/{lcm} covered twice (via {k}/{total})"
                        ));
                    }
                    covered[r] = true;
                    covered_count += 1;
                    r += total;
                }
            }
            if covered_count != lcm {
                let missing: Vec<usize> = covered
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &ok)| (!ok).then_some(i))
                    .take(5)
                    .collect();
                return Err(format!(
                    "incomplete wave ({set_name} {reps}): got {covered_count}/{lcm} shards, missing {missing:?}"
                ));
            }
            if *got_games != *expected_games {
                return Err(format!(
                    "incomplete wave ({set_name} {reps}): got {got_games} games, cfg declared {expected_games}"
                ));
            }
        }
        Ok(())
    }
}

/// Export one or more `teacher_corpus.rs` TSV shards to flat binary memmap
/// files inside `out_dir`.
///
/// * `decks`: decklists indexed by the seat indices recorded in the `game` rows.
/// * `lab_stride`: sample every `lab_stride`-th `lab` row within each game
///   (`1` keeps all; `4` is A2.3's registered 1-in-4 sampling).
/// * `both_perspectives`: if `true` (A2.3 registered), emits both the mover
///   row `(v + 1) / 2` and the opponent row `(1 - v) / 2`, each encoded from
///   its own `information_set::project`.
/// * `expected_base`: if `Some(b)`, every shard must carry a `cfg` row with
///   `base <b>` (guards against exporting held-out shards as training data).
/// * `expected_pimc`: if `Some(tok)` (e.g. `"pimc 16/160/10"`), every shard's
///   `cfg` row must carry `tok` (guards against mixing 32/320 relabels into
///   16/160 training exports).
#[allow(clippy::too_many_arguments)]
pub fn export_corpus_files(
    tsv_paths: &[impl AsRef<Path>],
    out_dir: impl AsRef<Path>,
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    lab_stride: usize,
    both_perspectives: bool,
    expected_base: Option<u64>,
    expected_pimc: Option<&str>,
) -> Result<ExportStats, String> {
    export_corpus_files_with_encoder(
        tsv_paths,
        out_dir,
        decks,
        registry,
        lab_stride,
        both_perspectives,
        expected_base,
        expected_pimc,
        CreaturePtMode::Printed,
    )
}

/// Like [`export_corpus_files`], selecting [`CreaturePtMode::Printed`] or
/// [`CreaturePtMode::Computed`] and recording `"encoder"` in `meta.json`.
#[allow(clippy::too_many_arguments)]
pub fn export_corpus_files_with_encoder(
    tsv_paths: &[impl AsRef<Path>],
    out_dir: impl AsRef<Path>,
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    lab_stride: usize,
    both_perspectives: bool,
    expected_base: Option<u64>,
    expected_pimc: Option<&str>,
    pt_mode: CreaturePtMode,
) -> Result<ExportStats, String> {
    export_corpus_files_with_leaf_encoder(
        tsv_paths,
        out_dir,
        decks,
        registry,
        lab_stride,
        both_perspectives,
        expected_base,
        expected_pimc,
        LeafEncoderKind::from(pt_mode),
    )
}

/// Like [`export_corpus_files`], selecting any [`LeafEncoderKind`]
/// (`BasicE2Printed`, `BasicE2Computed`, or `BasicE3`) and recording `"encoder"`
/// and `"dim"` in `meta.json`.
#[allow(clippy::too_many_arguments)]
pub fn export_corpus_files_with_leaf_encoder(
    tsv_paths: &[impl AsRef<Path>],
    out_dir: impl AsRef<Path>,
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    lab_stride: usize,
    both_perspectives: bool,
    expected_base: Option<u64>,
    expected_pimc: Option<&str>,
    encoder: LeafEncoderKind,
) -> Result<ExportStats, String> {
    export_corpus_files_with_options(
        tsv_paths,
        out_dir,
        decks,
        registry,
        lab_stride,
        both_perspectives,
        expected_base,
        expected_pimc,
        encoder,
        None,
        false,
    )
}

/// Full-featured exporter supporting both legacy PIMC shards (`emit_selfplay_sidecars = false`)
/// and A2.5b self-play shards (`emit_selfplay_sidecars = true`, writing `burst_phase.u8`
/// and `has_vsearch.u8`, preserving every `burst_phase == 2` handover without stride thinning,
/// cross-checking `phase` against `burst_start`/`burst_len`, and checking `expected_model_sha`).
#[allow(clippy::too_many_arguments)]
pub fn export_corpus_files_with_options(
    tsv_paths: &[impl AsRef<Path>],
    out_dir: impl AsRef<Path>,
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    lab_stride: usize,
    both_perspectives: bool,
    expected_base: Option<u64>,
    expected_pimc: Option<&str>,
    encoder: LeafEncoderKind,
    expected_model_sha: Option<&str>,
    emit_selfplay_sidecars: bool,
) -> Result<ExportStats, String> {
    if lab_stride == 0 {
        return Err("lab_stride must be >= 1".to_string());
    }
    let out_dir = out_dir.as_ref();
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let mut x_w = BufWriter::new(
        File::create(out_dir.join("X.f32")).map_err(|e| format!("create X.f32: {e}"))?,
    );
    let mut y_w = BufWriter::new(
        File::create(out_dir.join("y.f32")).map_err(|e| format!("create y.f32: {e}"))?,
    );
    let mut g_w = BufWriter::new(
        File::create(out_dir.join("game_idx.u32")).map_err(|e| format!("create game_idx.u32: {e}"))?,
    );
    let mut m_w = BufWriter::new(
        File::create(out_dir.join("is_mover.u8")).map_err(|e| format!("create is_mover.u8: {e}"))?,
    );
    let mut p_w = BufWriter::new(
        File::create(out_dir.join("perspective.u8")).map_err(|e| format!("create perspective.u8: {e}"))?,
    );
    let mut bp_w = if emit_selfplay_sidecars {
        Some(BufWriter::new(
            File::create(out_dir.join("burst_phase.u8"))
                .map_err(|e| format!("create burst_phase.u8: {e}"))?,
        ))
    } else {
        None
    };
    let mut hv_w = if emit_selfplay_sidecars {
        Some(BufWriter::new(
            File::create(out_dir.join("has_vsearch.u8"))
                .map_err(|e| format!("create has_vsearch.u8: {e}"))?,
        ))
    } else {
        None
    };
    let mut games_w = BufWriter::new(
        File::create(out_dir.join("games.tsv")).map_err(|e| format!("create games.tsv: {e}"))?,
    );
    writeln!(games_w, "game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows")
        .map_err(|e| format!("write games.tsv header: {e}"))?;

    let mut stats = ExportStats::default();
    let mut feat_buf = [0.0f32; BASIC_E3_DIM_TWO_PLAYERS];
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut waves = WaveTracker::default();
    let mut meta_set: Option<String> = None;
    let mut meta_base: Option<u64> = None;
    let mut meta_pimc: Option<String> = None;
    let mut meta_model_sha: Option<String> = None;
    let mut meta_burst: Option<String> = None;
    let mut cfg_burst_len: Option<usize> = None;

    for path in tsv_paths {
        let path = path.as_ref();
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let reader = BufReader::new(file);

        let mut saw_cfg = false;
        let mut file_wave: Option<WaveKey> = None;
        let mut file_games = 0u64;
        let mut pending_games: HashMap<String, ParsedGame> = HashMap::new();
        let mut pending_labs: HashMap<String, Vec<ParsedLab>> = HashMap::new();

        for (lineno, line) in reader.lines().enumerate() {
            let line = line.map_err(|e| format!("{}:{}: read error: {e}", path.display(), lineno + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "cfg" => {
                    saw_cfg = true;
                    if let Some(got_base) = parse_cfg_base(&f) {
                        if let Some(prev) = meta_base {
                            if prev != got_base {
                                return Err(format!(
                                    "{}:{}: mixed cfg base {got_base} != {prev}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_base = Some(got_base);
                        }
                        if let Some(expected) = expected_base {
                            if got_base != expected {
                                return Err(format!(
                                    "{}:{}: cfg base {got_base} != expected {expected}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        }
                    } else if expected_base.is_some() {
                        return Err(format!(
                            "{}:{}: cfg row missing `base <N>`",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    if let Some(s) = f.get(2).copied() {
                        if let Some(ref prev) = meta_set {
                            if prev != s {
                                return Err(format!(
                                    "{}:{}: mixed cfg set {s} != {prev}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_set = Some(s.to_string());
                        }
                    }
                    if let Some(got_pimc) = parse_cfg_pimc(&f) {
                        if let Some(ref prev) = meta_pimc {
                            if prev != got_pimc {
                                return Err(format!(
                                    "{}:{}: mixed cfg pimc {got_pimc:?} != {prev:?}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_pimc = Some(got_pimc.to_string());
                        }
                    }
                    if let Some(pimc) = expected_pimc {
                        if !f.contains(&pimc) {
                            return Err(format!(
                                "{}:{}: cfg row missing expected `{pimc}`",
                                path.display(),
                                lineno + 1
                            ));
                        }
                    }
                    if let Some(got_sha) = parse_cfg_model_sha(&f) {
                        if let Some(ref prev) = meta_model_sha {
                            if prev != got_sha {
                                return Err(format!(
                                    "{}:{}: mixed cfg model_sha {got_sha} != {prev}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_model_sha = Some(got_sha.to_string());
                        }
                        if let Some(exp_sha) = expected_model_sha {
                            if got_sha != exp_sha {
                                return Err(format!(
                                    "{}:{}: cfg model_sha {got_sha} != expected {exp_sha}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        }
                    } else if expected_model_sha.is_some() {
                        return Err(format!(
                            "{}:{}: cfg row missing `model_sha <hex>`",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    if let Some(got_burst) = parse_cfg_burst(&f) {
                        let parsed_len = parse_cfg_burst_len(got_burst)
                            .map_err(|e| format!("{}:{}: {e}", path.display(), lineno + 1))?;
                        if let Some(ref prev) = meta_burst {
                            if prev != got_burst {
                                return Err(format!(
                                    "{}:{}: mixed cfg burst {got_burst:?} != {prev:?}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_burst = Some(got_burst.to_string());
                            cfg_burst_len = parsed_len;
                        }
                    }
                    file_wave = waves.record_cfg(path, lineno + 1, &f)?;
                }
                "game" => {
                    if f.len() < 5 {
                        return Err(format!("{}:{}: malformed game row", path.display(), lineno + 1));
                    }
                    let key = f[1].to_string();
                    if !seen_keys.insert(key.clone()) {
                        return Err(format!(
                            "{}:{}: duplicate game key {key}",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    let (set, pair_or_deck, rep) = parse_game_key(&key)?;
                    let s0: usize = f[2].parse().map_err(|_| format!("{}:{}: bad seat0", path.display(), lineno + 1))?;
                    let s1: usize = f[3].parse().map_err(|_| format!("{}:{}: bad seat1", path.display(), lineno + 1))?;
                    let engine_seed: u64 = f[4].parse().map_err(|_| format!("{}:{}: bad seed", path.display(), lineno + 1))?;
                    if s0 >= decks.len() || s1 >= decks.len() {
                        return Err(format!("{}:{}: seat deck index out of bounds ({s0}, {s1} >= {})", path.display(), lineno + 1, decks.len()));
                    }
                    let burst_start = if let Some(tok) = f.get(7).copied() {
                        Some(
                            parse_game_burst_start(tok)
                                .map_err(|e| format!("{}:{}: {e}", path.display(), lineno + 1))?,
                        )
                    } else {
                        None
                    };
                    if emit_selfplay_sidecars && burst_start.is_none() {
                        return Err(format!(
                            "{}:{}: selfplay export requires burst_start= column on game row",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    pending_games.insert(
                        key.clone(),
                        ParsedGame { key, set, pair_or_deck, rep, seats: [s0, s1], engine_seed, burst_start },
                    );
                }
                "lab" => {
                    if f.len() < 8 {
                        return Err(format!("{}:{}: malformed lab row", path.display(), lineno + 1));
                    }
                    let key = f[1].to_string();
                    let decision_idx: usize = f[2].parse().map_err(|_| format!("{}:{}: bad decision idx", path.display(), lineno + 1))?;
                    let player: PlayerId = f[3].parse().map_err(|_| format!("{}:{}: bad player", path.display(), lineno + 1))?;
                    let turn: u32 = f[4].parse().map_err(|_| format!("{}:{}: bad turn", path.display(), lineno + 1))?;
                    let legal_len: usize = f[5].parse().map_err(|_| format!("{}:{}: bad legal_len", path.display(), lineno + 1))?;
                    let best_score: f32 = f[7].parse().map_err(|_| format!("{}:{}: bad best_score", path.display(), lineno + 1))?;
                    if !best_score.is_finite() {
                        return Err(format!("{}:{}: non-finite best_score {best_score}", path.display(), lineno + 1));
                    }
                    let sp_meta = if let Some(tok) = f.get(8).copied() {
                        parse_lab_selfplay_meta(tok)
                            .map_err(|e| format!("{}:{}: {e}", path.display(), lineno + 1))?
                    } else {
                        None
                    };
                    if emit_selfplay_sidecars && sp_meta.is_none() {
                        return Err(format!(
                            "{}:{}: selfplay export requires vsearch=...;phase=... on lab row",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    if !emit_selfplay_sidecars && sp_meta.is_some() {
                        return Err(format!(
                            "{}:{}: selfplay lab row encountered with emit_selfplay_sidecars=false",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    let (has_vsearch, burst_phase) = match sp_meta {
                        Some((vs, ph)) => (Some(vs), Some(ph)),
                        None => (None, None),
                    };
                    pending_labs.entry(key).or_default().push(ParsedLab {
                        decision_idx,
                        player,
                        turn,
                        legal_len,
                        best_score,
                        burst_phase,
                        has_vsearch,
                    });
                }
                "end" => {
                    if f.len() < 7 {
                        return Err(format!("{}:{}: malformed end row", path.display(), lineno + 1));
                    }
                    let key = f[1];
                    let g = pending_games.remove(key).ok_or_else(|| {
                        format!("{}:{}: end row for unknown game {key}", path.display(), lineno + 1)
                    })?;
                    let n_acts: usize = f[2].parse().map_err(|_| format!("{}:{}: bad decision count", path.display(), lineno + 1))?;
                    let ending = f[3];
                    let winner = f[4];
                    let acts: Vec<usize> = if f[6].is_empty() {
                        Vec::new()
                    } else {
                        f[6].split(',')
                            .map(|x| x.parse::<usize>().map_err(|_| format!("{}:{}: bad action index {x:?}", path.display(), lineno + 1)))
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    if acts.len() != n_acts {
                        return Err(format!("{}:{}: {} action count {} != {}", path.display(), lineno + 1, g.key, acts.len(), n_acts));
                    }
                    let labs = pending_labs.remove(key).unwrap_or_default();
                    let game_idx = stats.games as u32;
                    let game_rows = replay_and_export_game(
                        &g,
                        ending,
                        winner,
                        &acts,
                        &labs,
                        decks,
                        registry,
                        encoder,
                        lab_stride,
                        both_perspectives,
                        cfg_burst_len,
                        game_idx,
                        &mut feat_buf,
                        &mut x_w,
                        &mut y_w,
                        &mut g_w,
                        &mut m_w,
                        &mut p_w,
                        bp_w.as_mut(),
                        hv_w.as_mut(),
                        &mut stats,
                    )?;
                    writeln!(
                        games_w,
                        "{game_idx}\t{}\t{}\t{}\t{}\t{}\t{}\t{ending}\t{winner}\t{game_rows}",
                        g.key, g.set, g.pair_or_deck, g.rep, g.seats[0], g.seats[1]
                    )
                    .map_err(|e| format!("write games.tsv: {e}"))?;
                    stats.games += 1;
                    file_games += 1;
                }
                _ => {}
            }
        }

        if (expected_base.is_some() || expected_pimc.is_some() || expected_model_sha.is_some()) && !saw_cfg {
            return Err(format!("{}: missing cfg row", path.display()));
        }
        if !pending_games.is_empty() || !pending_labs.is_empty() {
            return Err(format!(
                "{}: unfinished games without end row ({} games, {} lab buckets)",
                path.display(),
                pending_games.len(),
                pending_labs.len()
            ));
        }
        if let Some(ref wk) = file_wave {
            waves.add_games(wk, file_games);
        }
    }

    waves.verify_complete()?;

    x_w.flush().map_err(|e| format!("flush X.f32: {e}"))?;
    y_w.flush().map_err(|e| format!("flush y.f32: {e}"))?;
    g_w.flush().map_err(|e| format!("flush game_idx.u32: {e}"))?;
    m_w.flush().map_err(|e| format!("flush is_mover.u8: {e}"))?;
    p_w.flush().map_err(|e| format!("flush perspective.u8: {e}"))?;
    if let Some(ref mut w) = bp_w {
        w.flush().map_err(|e| format!("flush burst_phase.u8: {e}"))?;
    }
    if let Some(ref mut w) = hv_w {
        w.flush().map_err(|e| format!("flush has_vsearch.u8: {e}"))?;
    }
    games_w.flush().map_err(|e| format!("flush games.tsv: {e}"))?;

    // Write provenance metadata (`meta.json`) so downstream training/audit scripts
    // verify base, set, budget, stride, encoder (and model_sha/burst for selfplay)
    // instead of trusting CLI paths alone.
    let meta_json = if emit_selfplay_sidecars {
        format!(
            "{{\n  \"set\": {},\n  \"base\": {},\n  \"pimc\": {},\n  \"model_sha\": {},\n  \"burst\": {},\n  \"has_burst_phase\": true,\n  \"has_vsearch\": true,\n  \"encoder\": \"{}\",\n  \"dim\": {},\n  \"lab_stride\": {},\n  \"both_perspectives\": {},\n  \"games\": {},\n  \"rows\": {}\n}}\n",
            meta_set.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
            meta_base.map(|b| b.to_string()).unwrap_or_else(|| "null".to_string()),
            meta_pimc.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
            meta_model_sha.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
            meta_burst.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
            encoder.meta_tag(),
            encoder.dim(),
            lab_stride,
            both_perspectives,
            stats.games,
            stats.rows,
        )
    } else {
        format!(
            "{{\n  \"set\": {},\n  \"base\": {},\n  \"pimc\": {},\n  \"encoder\": \"{}\",\n  \"dim\": {},\n  \"lab_stride\": {},\n  \"both_perspectives\": {},\n  \"games\": {},\n  \"rows\": {}\n}}\n",
            meta_set.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
            meta_base.map(|b| b.to_string()).unwrap_or_else(|| "null".to_string()),
            meta_pimc.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
            encoder.meta_tag(),
            encoder.dim(),
            lab_stride,
            both_perspectives,
            stats.games,
            stats.rows,
        )
    };
    std::fs::write(out_dir.join("meta.json"), meta_json)
        .map_err(|e| format!("write meta.json: {e}"))?;
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
fn replay_and_export_game(
    g: &ParsedGame,
    ending: &str,
    winner: &str,
    acts: &[usize],
    labs: &[ParsedLab],
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    encoder: LeafEncoderKind,
    lab_stride: usize,
    both_perspectives: bool,
    cfg_burst_len: Option<usize>,
    game_idx: u32,
    feat_buf: &mut [f32; BASIC_E3_DIM_TWO_PLAYERS],
    x_w: &mut BufWriter<File>,
    y_w: &mut BufWriter<File>,
    g_w: &mut BufWriter<File>,
    m_w: &mut BufWriter<File>,
    p_w: &mut BufWriter<File>,
    mut bp_w: Option<&mut BufWriter<File>>,
    mut hv_w: Option<&mut BufWriter<File>>,
    stats: &mut ExportStats,
) -> Result<u64, String> {
    let seat_decks = vec![decks[g.seats[0]].clone(), decks[g.seats[1]].clone()];
    let (mut state, mut yld) = new_game(seat_decks, registry, g.engine_seed);

    let mut lab_cursor = 0usize;
    let mut game_rows = 0u64;

    for (n, &act_idx) in acts.iter().enumerate() {
        let EngineYield::PendingDecision { player, legal_actions, .. } = yld else {
            return Err(format!("{} decision {n}: game ended early during replay", g.key));
        };
        if act_idx >= legal_actions.len() {
            return Err(format!("{} decision {n}: action index {act_idx} >= {}", g.key, legal_actions.len()));
        }

        if lab_cursor < labs.len() && labs[lab_cursor].decision_idx == n {
            let lab = &labs[lab_cursor];
            if lab.player != player || lab.turn != state.turn.turn_number || lab.legal_len != legal_actions.len() {
                return Err(format!(
                    "{} decision {n}: lab mismatch (file p={} t={} len={} vs replay p={} t={} len={})",
                    g.key, lab.player, lab.turn, lab.legal_len, player, state.turn.turn_number, legal_actions.len()
                ));
            }
            if let Some(got_phase) = lab.burst_phase {
                let expected_phase: u8 = match g.burst_start {
                    Some(None) => 0,
                    Some(Some(d)) => {
                        let bl = cfg_burst_len.ok_or_else(|| {
                            format!("{} decision {n}: burst_start={d} without burst len in cfg", g.key)
                        })?;
                        if n < d {
                            4
                        } else if n < d + bl {
                            1
                        } else if n == d + bl {
                            2
                        } else {
                            3
                        }
                    }
                    None => {
                        return Err(format!("{} decision {n}: lab has phase={got_phase} without game burst_start", g.key));
                    }
                };
                if got_phase != expected_phase {
                    return Err(format!(
                        "{} decision {n}: lab burst_phase={got_phase} != expected {expected_phase}",
                        g.key
                    ));
                }
            }
            stats.total_labs += 1;
            // Always emit exact burst-end handover (phase 2) without stride thinning.
            let keep_lab = lab.burst_phase == Some(2) || (lab_cursor % lab_stride == 0);
            if keep_lab {
                stats.sampled_labs += 1;
                let v = lab.best_score.clamp(-1.0, 1.0);
                let mover_y = ((v + 1.0) / 2.0).clamp(0.0, 1.0);
                write_projected_row(
                    &state, player, mover_y, 1, game_idx, encoder, feat_buf, x_w, y_w, g_w, m_w, p_w,
                )?;
                if let Some(w) = bp_w.as_deref_mut() {
                    w.write_all(&[lab.burst_phase.unwrap()]).map_err(|e| format!("write burst_phase.u8: {e}"))?;
                }
                if let Some(w) = hv_w.as_deref_mut() {
                    w.write_all(&[lab.has_vsearch.unwrap()]).map_err(|e| format!("write has_vsearch.u8: {e}"))?;
                }
                game_rows += 1;
                stats.rows += 1;

                if both_perspectives {
                    let opp: PlayerId = 1 - player;
                    let opp_y = ((1.0 - v) / 2.0).clamp(0.0, 1.0);
                    write_projected_row(
                        &state, opp, opp_y, 0, game_idx, encoder, feat_buf, x_w, y_w, g_w, m_w, p_w,
                    )?;
                    if let Some(w) = bp_w.as_deref_mut() {
                        w.write_all(&[lab.burst_phase.unwrap()]).map_err(|e| format!("write burst_phase.u8: {e}"))?;
                    }
                    if let Some(w) = hv_w.as_deref_mut() {
                        w.write_all(&[lab.has_vsearch.unwrap()]).map_err(|e| format!("write has_vsearch.u8: {e}"))?;
                    }
                    game_rows += 1;
                    stats.rows += 1;
                }
            }
            lab_cursor += 1;
        }

        let (s, y) = step(state, legal_actions[act_idx].clone(), registry);
        state = s;
        yld = y;
    }

    if lab_cursor != labs.len() {
        return Err(format!("{}: {} unconsumed lab rows after replay", g.key, labs.len() - lab_cursor));
    }

    // Verify terminal ending matches the recorded end row.
    match (ending, &yld) {
        ("win", EngineYield::GameOver(GameResult::Win(w))) if w.to_string() == winner => {}
        ("draw", EngineYield::GameOver(r)) if !matches!(r, GameResult::Win(_)) => {}
        ("wall" | "cap", EngineYield::PendingDecision { legal_actions, .. }) if !legal_actions.is_empty() => {}
        ("stuck", EngineYield::PendingDecision { legal_actions, .. }) if legal_actions.is_empty() => {}
        _ => return Err(format!("{}: recorded ending {ending}/{winner} disagrees with replay {yld:?}", g.key)),
    }

    Ok(game_rows)
}

#[allow(clippy::too_many_arguments)]
fn write_projected_row(
    state: &arcana_core::state::GameState,
    perspective: PlayerId,
    target: f32,
    is_mover: u8,
    game_idx: u32,
    encoder: LeafEncoderKind,
    feat_buf: &mut [f32; BASIC_E3_DIM_TWO_PLAYERS],
    x_w: &mut BufWriter<File>,
    y_w: &mut BufWriter<File>,
    g_w: &mut BufWriter<File>,
    m_w: &mut BufWriter<File>,
    p_w: &mut BufWriter<File>,
) -> Result<(), String> {
    let obs = project(state, perspective);
    let d = encoder.dim();
    encoder.encode_two_players_into(&obs.state, Some(perspective), &mut feat_buf[..d]);
    for &v in &feat_buf[..d] {
        x_w.write_all(&v.to_le_bytes()).map_err(|e| format!("write X.f32: {e}"))?;
    }
    y_w.write_all(&target.to_le_bytes()).map_err(|e| format!("write y.f32: {e}"))?;
    g_w.write_all(&game_idx.to_le_bytes()).map_err(|e| format!("write game_idx.u32: {e}"))?;
    m_w.write_all(&[is_mover]).map_err(|e| format!("write is_mover.u8: {e}"))?;
    p_w.write_all(&[perspective]).map_err(|e| format!("write perspective.u8: {e}"))?;
    Ok(())
}

// =============================================================================
// A2.5 Probe 2B sidecar exporter (BasicE3 extras + sparse 5-zone card IDs)
// =============================================================================

/// Summary returned by [`export_probe2b_extras`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeExtrasStats {
    pub games: u64,
    pub total_labs: u64,
    pub sampled_labs: u64,
    pub rows: u64,
    pub vocab_len: usize,
    pub total_tokens: u64,
}

/// Build a deterministic lexicographically-sorted card-name vocabulary over one
/// or more deck sets (e.g. 64 field decks + 5 capsule decks).
pub fn build_sorted_card_vocab(
    deck_sets: &[&[Vec<CardId>]],
    registry: &CardRegistry,
) -> (Vec<(SmallString, String)>, HashMap<SmallString, usize>) {
    let mut seen: HashSet<SmallString> = HashSet::new();
    let mut entries: Vec<(SmallString, String)> = Vec::new();
    for decks in deck_sets {
        for deck in *decks {
            for &cid in deck {
                if let Some(def) = registry.get(cid) {
                    if seen.insert(def.name) {
                        if let Some(name_str) = registry.interner().resolve(def.name) {
                            if !name_str.is_empty() {
                                entries.push((def.name, name_str.to_string()));
                            }
                        }
                    }
                }
            }
        }
    }
    entries.sort_by(|a, b| a.1.cmp(&b.1));
    let index: HashMap<SmallString, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, (sym, _))| (*sym, i))
        .collect();
    (entries, index)
}

/// Export row-aligned A2.5 Probe 2B sidecar arrays (`X_extra.f32`, `id_tokens.u16`,
/// `id_offsets.u64`, `vocab.tsv`, `probe_meta.json`) without duplicating `X.f32`
/// or labels from an existing `export_computed` directory.
///
/// Every row uses the exact same game order, `lab_stride`, perspective order, and
/// `information_set::project` boundary as [`export_corpus_files_with_encoder`].
#[allow(clippy::too_many_arguments)]
pub fn export_probe2b_extras(
    tsv_paths: &[impl AsRef<Path>],
    out_dir: impl AsRef<Path>,
    decks: &[Vec<CardId>],
    vocab_entries: &[(SmallString, String)],
    vocab_index: &HashMap<SmallString, usize>,
    registry: &CardRegistry,
    lab_stride: usize,
    both_perspectives: bool,
    expected_base: Option<u64>,
    expected_pimc: Option<&str>,
) -> Result<ProbeExtrasStats, String> {
    if lab_stride == 0 {
        return Err("lab_stride must be >= 1".to_string());
    }
    let vocab_len = vocab_entries.len();
    if vocab_len * VISIBLE_ID_ZONES > u16::MAX as usize {
        return Err(format!(
            "vocab_len ({vocab_len}) * VISIBLE_ID_ZONES ({VISIBLE_ID_ZONES}) exceeds u16::MAX"
        ));
    }

    let out_dir = out_dir.as_ref();
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let mut vocab_w = BufWriter::new(
        File::create(out_dir.join("vocab.tsv")).map_err(|e| format!("create vocab.tsv: {e}"))?,
    );
    writeln!(vocab_w, "idx\tname").map_err(|e| format!("write vocab.tsv header: {e}"))?;
    for (idx, (_, name)) in vocab_entries.iter().enumerate() {
        writeln!(vocab_w, "{idx}\t{name}").map_err(|e| format!("write vocab.tsv: {e}"))?;
    }
    vocab_w.flush().map_err(|e| format!("flush vocab.tsv: {e}"))?;

    let mut x_w = BufWriter::new(
        File::create(out_dir.join("X_extra.f32")).map_err(|e| format!("create X_extra.f32: {e}"))?,
    );
    let mut tok_w = BufWriter::new(
        File::create(out_dir.join("id_tokens.u16"))
            .map_err(|e| format!("create id_tokens.u16: {e}"))?,
    );
    let mut off_w = BufWriter::new(
        File::create(out_dir.join("id_offsets.u64"))
            .map_err(|e| format!("create id_offsets.u64: {e}"))?,
    );
    // Standard CSR offsets: N + 1 entries, starting with 0.
    off_w
        .write_all(&0u64.to_le_bytes())
        .map_err(|e| format!("write id_offsets.u64: {e}"))?;

    let mut stats = ProbeExtrasStats {
        vocab_len,
        ..Default::default()
    };
    let mut extra_buf = [0.0f32; BASIC_E3_EXTRA_DIM_TWO_PLAYERS];
    let mut row_tokens: Vec<u16> = Vec::with_capacity(64);
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut waves = WaveTracker::default();
    let mut meta_set: Option<String> = None;
    let mut meta_base: Option<u64> = None;
    let mut meta_pimc: Option<String> = None;

    for path in tsv_paths {
        let path = path.as_ref();
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let reader = BufReader::new(file);

        let mut saw_cfg = false;
        let mut file_wave: Option<WaveKey> = None;
        let mut file_games = 0u64;
        let mut pending_games: HashMap<String, ParsedGame> = HashMap::new();
        let mut pending_labs: HashMap<String, Vec<ParsedLab>> = HashMap::new();

        for (lineno, line) in reader.lines().enumerate() {
            let line = line.map_err(|e| format!("{}:{}: read error: {e}", path.display(), lineno + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "cfg" => {
                    saw_cfg = true;
                    if let Some(got_base) = parse_cfg_base(&f) {
                        if let Some(prev) = meta_base {
                            if prev != got_base {
                                return Err(format!(
                                    "{}:{}: mixed cfg base {got_base} != {prev}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_base = Some(got_base);
                        }
                        if let Some(expected) = expected_base {
                            if got_base != expected {
                                return Err(format!(
                                    "{}:{}: cfg base {got_base} != expected {expected}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        }
                    } else if expected_base.is_some() {
                        return Err(format!(
                            "{}:{}: cfg row missing `base <N>`",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    if let Some(s) = f.get(2).copied() {
                        if let Some(ref prev) = meta_set {
                            if prev != s {
                                return Err(format!(
                                    "{}:{}: mixed cfg set {s} != {prev}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_set = Some(s.to_string());
                        }
                    }
                    if let Some(got_pimc) = parse_cfg_pimc(&f) {
                        if let Some(ref prev) = meta_pimc {
                            if prev != got_pimc {
                                return Err(format!(
                                    "{}:{}: mixed cfg pimc {got_pimc:?} != {prev:?}",
                                    path.display(),
                                    lineno + 1
                                ));
                            }
                        } else {
                            meta_pimc = Some(got_pimc.to_string());
                        }
                    }
                    if let Some(pimc) = expected_pimc {
                        if !f.contains(&pimc) {
                            return Err(format!(
                                "{}:{}: cfg row missing expected `{pimc}`",
                                path.display(),
                                lineno + 1
                            ));
                        }
                    }
                    file_wave = waves.record_cfg(path, lineno + 1, &f)?;
                }
                "game" => {
                    if f.len() < 5 {
                        return Err(format!("{}:{}: malformed game row", path.display(), lineno + 1));
                    }
                    let key = f[1].to_string();
                    if !seen_keys.insert(key.clone()) {
                        return Err(format!(
                            "{}:{}: duplicate game key {key}",
                            path.display(),
                            lineno + 1
                        ));
                    }
                    let (set, pair_or_deck, rep) = parse_game_key(&key)?;
                    let s0: usize = f[2].parse().map_err(|_| format!("{}:{}: bad seat0", path.display(), lineno + 1))?;
                    let s1: usize = f[3].parse().map_err(|_| format!("{}:{}: bad seat1", path.display(), lineno + 1))?;
                    let engine_seed: u64 = f[4].parse().map_err(|_| format!("{}:{}: bad seed", path.display(), lineno + 1))?;
                    if s0 >= decks.len() || s1 >= decks.len() {
                        return Err(format!("{}:{}: seat deck index out of bounds ({s0}, {s1} >= {})", path.display(), lineno + 1, decks.len()));
                    }
                    pending_games.insert(
                        key.clone(),
                        ParsedGame { key, set, pair_or_deck, rep, seats: [s0, s1], engine_seed, burst_start: None },
                    );
                }
                "lab" => {
                    if f.len() < 8 {
                        return Err(format!("{}:{}: malformed lab row", path.display(), lineno + 1));
                    }
                    let key = f[1].to_string();
                    let decision_idx: usize = f[2].parse().map_err(|_| format!("{}:{}: bad decision idx", path.display(), lineno + 1))?;
                    let player: PlayerId = f[3].parse().map_err(|_| format!("{}:{}: bad player", path.display(), lineno + 1))?;
                    let turn: u32 = f[4].parse().map_err(|_| format!("{}:{}: bad turn", path.display(), lineno + 1))?;
                    let legal_len: usize = f[5].parse().map_err(|_| format!("{}:{}: bad legal_len", path.display(), lineno + 1))?;
                    let best_score: f32 = f[7].parse().map_err(|_| format!("{}:{}: bad best_score", path.display(), lineno + 1))?;
                    if !best_score.is_finite() {
                        return Err(format!("{}:{}: non-finite best_score {best_score}", path.display(), lineno + 1));
                    }
                    pending_labs.entry(key).or_default().push(ParsedLab {
                        decision_idx,
                        player,
                        turn,
                        legal_len,
                        best_score,
                        burst_phase: None,
                        has_vsearch: None,
                    });
                }
                "end" => {
                    if f.len() < 7 {
                        return Err(format!("{}:{}: malformed end row", path.display(), lineno + 1));
                    }
                    let key = f[1];
                    let g = pending_games.remove(key).ok_or_else(|| {
                        format!("{}:{}: end row for unknown game {key}", path.display(), lineno + 1)
                    })?;
                    let n_acts: usize = f[2].parse().map_err(|_| format!("{}:{}: bad decision count", path.display(), lineno + 1))?;
                    let ending = f[3];
                    let winner = f[4];
                    let acts: Vec<usize> = if f[6].is_empty() {
                        Vec::new()
                    } else {
                        f[6].split(',')
                            .map(|x| x.parse::<usize>().map_err(|_| format!("{}:{}: bad action index {x:?}", path.display(), lineno + 1)))
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    if acts.len() != n_acts {
                        return Err(format!("{}:{}: {} action count {} != {}", path.display(), lineno + 1, g.key, acts.len(), n_acts));
                    }
                    let labs = pending_labs.remove(key).unwrap_or_default();
                    replay_and_export_probe_game(
                        &g,
                        ending,
                        winner,
                        &acts,
                        &labs,
                        decks,
                        vocab_index,
                        vocab_len,
                        registry,
                        lab_stride,
                        both_perspectives,
                        &mut extra_buf,
                        &mut row_tokens,
                        &mut x_w,
                        &mut tok_w,
                        &mut off_w,
                        &mut stats,
                    )?;
                    stats.games += 1;
                    file_games += 1;
                }
                _ => {}
            }
        }

        if (expected_base.is_some() || expected_pimc.is_some()) && !saw_cfg {
            return Err(format!("{}: missing cfg row", path.display()));
        }
        if !pending_games.is_empty() || !pending_labs.is_empty() {
            return Err(format!(
                "{}: unfinished games without end row ({} games, {} lab buckets)",
                path.display(),
                pending_games.len(),
                pending_labs.len()
            ));
        }
        if let Some(ref wk) = file_wave {
            waves.add_games(wk, file_games);
        }
    }

    waves.verify_complete()?;

    x_w.flush().map_err(|e| format!("flush X_extra.f32: {e}"))?;
    tok_w.flush().map_err(|e| format!("flush id_tokens.u16: {e}"))?;
    off_w.flush().map_err(|e| format!("flush id_offsets.u64: {e}"))?;

    let meta_json = format!(
        "{{\n  \"set\": {},\n  \"base\": {},\n  \"pimc\": {},\n  \"lab_stride\": {},\n  \"both_perspectives\": {},\n  \"extra_dim\": {},\n  \"vocab_len\": {},\n  \"id_zones\": {},\n  \"games\": {},\n  \"rows\": {},\n  \"total_tokens\": {}\n}}\n",
        meta_set.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
        meta_base.map(|b| b.to_string()).unwrap_or_else(|| "null".to_string()),
        meta_pimc.as_deref().map(|s| format!("\"{s}\"")).unwrap_or_else(|| "null".to_string()),
        lab_stride,
        both_perspectives,
        BASIC_E3_EXTRA_DIM_TWO_PLAYERS,
        vocab_len,
        VISIBLE_ID_ZONES,
        stats.games,
        stats.rows,
        stats.total_tokens,
    );
    std::fs::write(out_dir.join("probe_meta.json"), meta_json)
        .map_err(|e| format!("write probe_meta.json: {e}"))?;
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
fn replay_and_export_probe_game(
    g: &ParsedGame,
    ending: &str,
    winner: &str,
    acts: &[usize],
    labs: &[ParsedLab],
    decks: &[Vec<CardId>],
    vocab_index: &HashMap<SmallString, usize>,
    vocab_len: usize,
    registry: &CardRegistry,
    lab_stride: usize,
    both_perspectives: bool,
    extra_buf: &mut [f32; BASIC_E3_EXTRA_DIM_TWO_PLAYERS],
    row_tokens: &mut Vec<u16>,
    x_w: &mut BufWriter<File>,
    tok_w: &mut BufWriter<File>,
    off_w: &mut BufWriter<File>,
    stats: &mut ProbeExtrasStats,
) -> Result<(), String> {
    let seat_decks = vec![decks[g.seats[0]].clone(), decks[g.seats[1]].clone()];
    let (mut state, mut yld) = new_game(seat_decks, registry, g.engine_seed);

    let mut lab_cursor = 0usize;
    for (n, &act_idx) in acts.iter().enumerate() {
        let EngineYield::PendingDecision { player, legal_actions, .. } = yld else {
            return Err(format!("{} decision {n}: game ended early during replay", g.key));
        };
        if act_idx >= legal_actions.len() {
            return Err(format!("{} decision {n}: action index {act_idx} >= {}", g.key, legal_actions.len()));
        }

        if lab_cursor < labs.len() && labs[lab_cursor].decision_idx == n {
            let lab = &labs[lab_cursor];
            if lab.player != player || lab.turn != state.turn.turn_number || lab.legal_len != legal_actions.len() {
                return Err(format!(
                    "{} decision {n}: lab mismatch (file p={} t={} len={} vs replay p={} t={} len={})",
                    g.key, lab.player, lab.turn, lab.legal_len, player, state.turn.turn_number, legal_actions.len()
                ));
            }
            stats.total_labs += 1;
            if lab_cursor % lab_stride == 0 {
                stats.sampled_labs += 1;
                write_probe_row(
                    &state, player, vocab_index, vocab_len, extra_buf, row_tokens, x_w, tok_w, off_w, stats,
                )?;
                if both_perspectives {
                    let opp: PlayerId = 1 - player;
                    write_probe_row(
                        &state, opp, vocab_index, vocab_len, extra_buf, row_tokens, x_w, tok_w, off_w, stats,
                    )?;
                }
            }
            lab_cursor += 1;
        }

        let (s, y) = step(state, legal_actions[act_idx].clone(), registry);
        state = s;
        yld = y;
    }

    if lab_cursor != labs.len() {
        return Err(format!("{}: {} unconsumed lab rows after replay", g.key, labs.len() - lab_cursor));
    }

    match (ending, &yld) {
        ("win", EngineYield::GameOver(GameResult::Win(w))) if w.to_string() == winner => {}
        ("draw", EngineYield::GameOver(r)) if !matches!(r, GameResult::Win(_)) => {}
        ("wall" | "cap", EngineYield::PendingDecision { legal_actions, .. }) if !legal_actions.is_empty() => {}
        ("stuck", EngineYield::PendingDecision { legal_actions, .. }) if legal_actions.is_empty() => {}
        _ => return Err(format!("{}: recorded ending {ending}/{winner} disagrees with replay {yld:?}", g.key)),
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_probe_row(
    state: &arcana_core::state::GameState,
    perspective: PlayerId,
    vocab_index: &HashMap<SmallString, usize>,
    vocab_len: usize,
    extra_buf: &mut [f32; BASIC_E3_EXTRA_DIM_TWO_PLAYERS],
    row_tokens: &mut Vec<u16>,
    x_w: &mut BufWriter<File>,
    tok_w: &mut BufWriter<File>,
    off_w: &mut BufWriter<File>,
    stats: &mut ProbeExtrasStats,
) -> Result<(), String> {
    let obs = project(state, perspective);
    encode_e3_extras_into(&obs.state, Some(perspective), extra_buf);
    for &v in extra_buf.iter() {
        x_w.write_all(&v.to_le_bytes()).map_err(|e| format!("write X_extra.f32: {e}"))?;
    }
    row_tokens.clear();
    collect_visible_card_tokens(&obs.state, Some(perspective), vocab_index, vocab_len, row_tokens);
    for &tok in row_tokens.iter() {
        tok_w.write_all(&tok.to_le_bytes()).map_err(|e| format!("write id_tokens.u16: {e}"))?;
    }
    stats.total_tokens += row_tokens.len() as u64;
    off_w
        .write_all(&stats.total_tokens.to_le_bytes())
        .map_err(|e| format!("write id_offsets.u64: {e}"))?;
    stats.rows += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::{BasicE2Encoder, Encoder, BASIC_E2_DIM_TWO_PLAYERS};
    use crate::search::{RandomStatePolicy, StatePolicy};

    /// Build a synthetic `teacher_corpus.rs`-format TSV shard by playing two
    /// real games with `RandomStatePolicy` and recording deterministic `lab`
    /// scores at every multi-action decision.
    fn make_synthetic_tsv(
        reg: &CardRegistry,
        decks: &[Vec<CardId>],
        path: &Path,
    ) -> Vec<(u64, usize, PlayerId, f32)> {
        let mut f = File::create(path).unwrap();
        writeln!(f, "cfg\tcorpus\tfield\tbase 9999\treps 0..2\tshard 0/1\tpimc 16/160/10\tgames 2").unwrap();
        let mut recorded_labs = Vec::new();
        for rep in 0..2u64 {
            let seed = 90_000 + rep;
            let key = format!("field:0:{rep}");
            writeln!(f, "game\t{key}\t0\t1\t{seed}\t1\t2").unwrap();
            let mut p0 = RandomStatePolicy::new(seed ^ 1);
            let mut p1 = RandomStatePolicy::new(seed ^ 2);
            let (mut state, mut yld) = new_game(vec![decks[0].clone(), decks[1].clone()], reg, seed);
            let mut acts = Vec::new();
            let (ending, winner) = loop {
                match yld {
                    EngineYield::GameOver(GameResult::Win(w)) => break ("win", w.to_string()),
                    EngineYield::GameOver(_) => break ("draw", "-".to_string()),
                    EngineYield::PendingDecision { player, legal_actions, .. } => {
                        if legal_actions.is_empty() {
                            break ("stuck", "-".to_string());
                        }
                        if acts.len() >= 120 {
                            break ("cap", "-".to_string());
                        }
                        let a = if player == 0 {
                            p0.choose(&state, reg, player, &legal_actions)
                        } else {
                            p1.choose(&state, reg, player, &legal_actions)
                        };
                        let idx = legal_actions.iter().position(|x| *x == a).unwrap();
                        if legal_actions.len() > 1 {
                            let score = (((acts.len() % 11) as f32) - 5.0) / 5.0;
                            writeln!(
                                f,
                                "lab\t{key}\t{}\t{player}\t{}\t{}\t{idx}\t{score:.4}\t{idx}:{score:.4}",
                                acts.len(),
                                state.turn.turn_number,
                                legal_actions.len()
                            )
                            .unwrap();
                            recorded_labs.push((rep, acts.len(), player, score));
                        }
                        acts.push(idx);
                        let (s, y) = step(state, a, reg);
                        state = s;
                        yld = y;
                    }
                }
            };
            let list: Vec<String> = acts.iter().map(|i| i.to_string()).collect();
            writeln!(f, "end\t{key}\t{}\t{ending}\t{winner}\t0.01\t{}", acts.len(), list.join(",")).unwrap();
        }
        recorded_labs
    }

    #[test]
    fn export_corpus_replays_projects_samples_and_validates() {
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];

        let tmp = std::env::temp_dir().join(format!("arcana_corpus_export_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tsv = tmp.join("shard0.tsv");
        let out = tmp.join("out");

        let labs = make_synthetic_tsv(&reg, &decks, &tsv);
        assert!(labs.len() >= 8, "need enough labeled states for stride=4 test");

        let stats = export_corpus_files(
            &[&tsv],
            &out,
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
        )
        .expect("export succeeds");
        assert_eq!(stats.games, 2);
        assert_eq!(stats.total_labs, labs.len() as u64);
        assert_eq!(stats.rows, stats.sampled_labs * 2);

        // Verify provenance meta.json matches export parameters.
        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["set"], "field");
        assert_eq!(meta["base"], 9999);
        assert_eq!(meta["pimc"], "pimc 16/160/10");
        assert_eq!(meta["encoder"], "basic_e2_printed_pt");
        assert_eq!(meta["lab_stride"], 4);
        assert_eq!(meta["both_perspectives"], true);
        assert_eq!(meta["games"], 2);
        assert_eq!(meta["rows"], stats.rows);

        // Computed-PT export writes `"encoder": "basic_e2_computed_pt"` and same shape.
        let out_comp = tmp.join("out_comp");
        let stats_comp = export_corpus_files_with_encoder(
            &[&tsv],
            &out_comp,
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
            CreaturePtMode::Computed,
        )
        .expect("computed-pt export succeeds");
        assert_eq!(stats_comp, stats);
        let meta_comp: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out_comp.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta_comp["encoder"], "basic_e2_computed_pt");

        // Verify binary file sizes match exact shapes.
        let x_bytes = std::fs::read(out.join("X.f32")).unwrap();
        let y_bytes = std::fs::read(out.join("y.f32")).unwrap();
        let g_bytes = std::fs::read(out.join("game_idx.u32")).unwrap();
        let m_bytes = std::fs::read(out.join("is_mover.u8")).unwrap();
        let p_bytes = std::fs::read(out.join("perspective.u8")).unwrap();
        assert_eq!(x_bytes.len(), stats.rows as usize * BASIC_E2_DIM_TWO_PLAYERS * 4);
        assert_eq!(y_bytes.len(), stats.rows as usize * 4);
        assert_eq!(g_bytes.len(), stats.rows as usize * 4);
        assert_eq!(m_bytes.len(), stats.rows as usize);
        assert_eq!(p_bytes.len(), stats.rows as usize);
        for pair in 0..(stats.sampled_labs as usize) {
            assert_eq!(p_bytes[2 * pair] + p_bytes[2 * pair + 1], 1);
        }

        // Every mover/opponent pair sums to 1.0 and alternates mover=1, opp=0.
        let ys: Vec<f32> = y_bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        for pair in 0..(stats.sampled_labs as usize) {
            assert_eq!(m_bytes[2 * pair], 1);
            assert_eq!(m_bytes[2 * pair + 1], 0);
            assert!((ys[2 * pair] + ys[2 * pair + 1] - 1.0).abs() < 1e-6);
        }

        // Verify row 0 matches a fresh replay's projected encoding bit-for-bit.
        let first_decision = labs[0].1;
        let first_player = labs[0].2;
        let (mut s, mut yld) = new_game(decks.clone(), &reg, 90_000);
        let mut p0 = RandomStatePolicy::new(90_000 ^ 1);
        let mut p1 = RandomStatePolicy::new(90_000 ^ 2);
        for _ in 0..first_decision {
            let EngineYield::PendingDecision { player, legal_actions, .. } = yld else { panic!() };
            let a = if player == 0 {
                p0.choose(&s, &reg, player, &legal_actions)
            } else {
                p1.choose(&s, &reg, player, &legal_actions)
            };
            (s, yld) = step(s, a, &reg);
        }
        let expected_x = BasicE2Encoder::for_two_players().encode(&project(&s, first_player).state, Some(first_player));
        let got_x: Vec<f32> = x_bytes[..BASIC_E2_DIM_TWO_PLAYERS * 4]
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(got_x, expected_x, "exported feature vector must match projected encoding bit-for-bit");

        // Corrupt a lab row's player and confirm export refuses it.
        let bad_tsv = tmp.join("bad.tsv");
        let text = std::fs::read_to_string(&tsv).unwrap();
        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        let first_lab = lines.iter().position(|l| l.starts_with("lab\t")).unwrap();
        let mut parts: Vec<&str> = lines[first_lab].split('\t').collect();
        let flipped = if parts[3] == "0" { "1" } else { "0" };
        parts[3] = flipped;
        lines[first_lab] = parts.join("\t");
        std::fs::write(&bad_tsv, lines.join("\n")).unwrap();
        assert!(export_corpus_files(
            &[&bad_tsv],
            tmp.join("bad_out"),
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
        )
        .is_err());

        // Wrong expected_base must fail loudly (guards against exporting held-out as training).
        let err = export_corpus_files(
            &[&tsv],
            tmp.join("wrong_base_out"),
            &decks,
            &reg,
            4,
            true,
            Some(20000),
            Some("pimc 16/160/10"),
        )
        .unwrap_err();
        assert!(err.contains("cfg base 9999 != expected 20000"), "unexpected err: {err}");

        // Wrong expected_pimc must fail loudly (guards against exporting 32/320 as 16/160).
        let err = export_corpus_files(
            &[&tsv],
            tmp.join("wrong_pimc_out"),
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 32/320/10"),
        )
        .unwrap_err();
        assert!(err.contains("missing expected `pimc 32/320/10`"), "unexpected err: {err}");

        // Duplicate shard file must fail on duplicate shard index; two distinct shards
        // containing a repeated game key must fail on duplicate game key.
        let err = export_corpus_files(
            &[&tsv, &tsv],
            tmp.join("dup_shard_out"),
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
        )
        .unwrap_err();
        assert!(err.contains("duplicate shard index"), "unexpected err: {err}");

        let dup_s0 = tmp.join("dup_s0.tsv");
        let dup_s1 = tmp.join("dup_s1.tsv");
        std::fs::write(&dup_s0, text.replace("shard 0/1", "shard 0/2").replace("games 2", "games 4")).unwrap();
        std::fs::write(&dup_s1, text.replace("shard 0/1", "shard 1/2").replace("games 2", "games 4")).unwrap();
        let err = export_corpus_files(
            &[&dup_s0, &dup_s1],
            tmp.join("dup_game_out"),
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
        )
        .unwrap_err();
        assert!(err.contains("duplicate game key"), "unexpected err: {err}");

        // Incomplete shard wave (declares 0/2 shards) must fail loudly.
        let inc_shard_tsv = tmp.join("inc_shard.tsv");
        std::fs::write(&inc_shard_tsv, text.replace("shard 0/1", "shard 0/2")).unwrap();
        let err = export_corpus_files(
            &[&inc_shard_tsv],
            tmp.join("inc_shard_out"),
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
        )
        .unwrap_err();
        assert!(err.contains("incomplete wave") && err.contains("1/2 shards"), "unexpected err: {err}");

        // Game-count mismatch (declares games 3 when only 2 played) must fail loudly.
        let inc_games_tsv = tmp.join("inc_games.tsv");
        std::fs::write(&inc_games_tsv, text.replace("games 2", "games 3")).unwrap();
        let err = export_corpus_files(
            &[&inc_games_tsv],
            tmp.join("inc_games_out"),
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
        )
        .unwrap_err();
        assert!(err.contains("got 2 games, cfg declared 3"), "unexpected err: {err}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sha256_and_verified_shard_listing_guards() {
        // FIPS 180-4 SHA-256 test vectors.
        assert_eq!(
            sha256_reader_hex(std::io::Cursor::new(b"")).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_reader_hex(std::io::Cursor::new(b"abc")).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_reader_hex(std::io::Cursor::new(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            ))
            .unwrap(),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );

        let tmp = std::env::temp_dir().join(format!("arcana_shard_list_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let tsv = tmp.join("0.tsv");
        let ok = tmp.join("0.tsv.ok");
        let err_sidecar = tmp.join("0.err");
        std::fs::write(&tsv, b"cfg\tcorpus\tfield\tbase 22000\tpimc 16/160/10\n").unwrap();
        let digest = sha256_file_hex(&tsv).unwrap();
        std::fs::write(&ok, format!("{digest}\n")).unwrap();
        std::fs::write(&err_sidecar, b"").unwrap();

        // Valid directory with .tsv, .tsv.ok, and .err returns only the .tsv.
        let listed = list_verified_tsv_shards(&tmp).expect("valid dir should pass");
        assert_eq!(listed, vec![tsv.clone()]);

        // Corrupted .tsv.ok sha256 must fail.
        std::fs::write(&ok, format!("{}\n", "0".repeat(64))).unwrap();
        let err = list_verified_tsv_shards(&tmp).unwrap_err();
        assert!(err.contains("sha256 mismatch"), "unexpected err: {err}");

        // Restore valid .ok, then add orphan 1.err without 1.tsv -> must fail.
        std::fs::write(&ok, format!("{digest}\n")).unwrap();
        std::fs::write(tmp.join("1.err"), b"").unwrap();
        let err = list_verified_tsv_shards(&tmp).unwrap_err();
        assert!(err.contains("orphan sidecar 1.err"), "unexpected err: {err}");
        std::fs::remove_file(tmp.join("1.err")).unwrap();

        // Missing .tsv.ok must fail.
        std::fs::remove_file(&ok).unwrap();
        let err = list_verified_tsv_shards(&tmp).unwrap_err();
        assert!(err.contains("missing/unreadable sidecar"), "unexpected err: {err}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn export_probe2b_extras_aligns_with_base_export_and_csr_invariants() {
        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];

        let tmp = std::env::temp_dir().join(format!("arcana_probe2b_export_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tsv = tmp.join("shard0.tsv");
        let base_out = tmp.join("base_out");
        let probe_out = tmp.join("probe_out");

        let _labs = make_synthetic_tsv(&reg, &decks, &tsv);
        let base_stats = export_corpus_files_with_encoder(
            &[&tsv],
            &base_out,
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
            CreaturePtMode::Computed,
        )
        .expect("base export succeeds");

        let (vocab_entries, vocab_index) = build_sorted_card_vocab(&[&decks], &reg);
        assert!(!vocab_entries.is_empty());

        let probe_stats = export_probe2b_extras(
            &[&tsv],
            &probe_out,
            &decks,
            &vocab_entries,
            &vocab_index,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
        )
        .expect("probe extras export succeeds");

        assert_eq!(probe_stats.games, base_stats.games);
        assert_eq!(probe_stats.total_labs, base_stats.total_labs);
        assert_eq!(probe_stats.sampled_labs, base_stats.sampled_labs);
        assert_eq!(probe_stats.rows, base_stats.rows);
        assert_eq!(probe_stats.vocab_len, vocab_entries.len());
        assert!(probe_stats.total_tokens > 0);

        let x_bytes = std::fs::read(probe_out.join("X_extra.f32")).unwrap();
        let tok_bytes = std::fs::read(probe_out.join("id_tokens.u16")).unwrap();
        let off_bytes = std::fs::read(probe_out.join("id_offsets.u64")).unwrap();
        assert_eq!(
            x_bytes.len(),
            probe_stats.rows as usize * BASIC_E3_EXTRA_DIM_TWO_PLAYERS * 4
        );
        assert_eq!(tok_bytes.len(), probe_stats.total_tokens as usize * 2);
        assert_eq!(off_bytes.len(), (probe_stats.rows as usize + 1) * 8);

        // CSR offsets must start at 0, be non-decreasing, and end at total_tokens;
        // every token must be < vocab_len * VISIBLE_ID_ZONES.
        let offsets: Vec<u64> = off_bytes
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect();
        assert_eq!(offsets[0], 0);
        assert_eq!(*offsets.last().unwrap(), probe_stats.total_tokens);
        for w in offsets.windows(2) {
            assert!(w[1] >= w[0]);
        }
        let max_tok = (probe_stats.vocab_len * VISIBLE_ID_ZONES) as u16;
        for c in tok_bytes.chunks_exact(2) {
            let tok = u16::from_le_bytes([c[0], c[1]]);
            assert!(tok < max_tok, "token {tok} out of range < {max_tok}");
        }

        // Native BasicE3 export must equal Computed (0..123) ++ X_extra.f32 (123..167) bit-for-bit.
        let e3_out = tmp.join("e3_out");
        let e3_stats = export_corpus_files_with_leaf_encoder(
            &[&tsv],
            &e3_out,
            &decks,
            &reg,
            4,
            true,
            Some(9999),
            Some("pimc 16/160/10"),
            LeafEncoderKind::BasicE3,
        )
        .expect("native basic_e3 export succeeds");
        assert_eq!(e3_stats, base_stats);
        let e3_meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(e3_out.join("meta.json")).unwrap()).unwrap();
        assert_eq!(e3_meta["encoder"], "basic_e3");
        assert_eq!(e3_meta["dim"], BASIC_E3_DIM_TWO_PLAYERS);

        let base_x_bytes = std::fs::read(base_out.join("X.f32")).unwrap();
        let e3_x_bytes = std::fs::read(e3_out.join("X.f32")).unwrap();
        assert_eq!(
            e3_x_bytes.len(),
            e3_stats.rows as usize * BASIC_E3_DIM_TWO_PLAYERS * 4
        );
        let base_stride = BASIC_E2_DIM_TWO_PLAYERS * 4;
        let extra_stride = BASIC_E3_EXTRA_DIM_TWO_PLAYERS * 4;
        let e3_stride = BASIC_E3_DIM_TWO_PLAYERS * 4;
        for r in 0..(e3_stats.rows as usize) {
            let row_e3 = &e3_x_bytes[r * e3_stride..(r + 1) * e3_stride];
            assert_eq!(
                &row_e3[..base_stride],
                &base_x_bytes[r * base_stride..(r + 1) * base_stride],
                "row {r} E2 prefix mismatch"
            );
            assert_eq!(
                &row_e3[base_stride..],
                &x_bytes[r * extra_stride..(r + 1) * extra_stride],
                "row {r} E3 extra suffix mismatch"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// CLI-style runner for A2.5 Probe 2B training-only sidecar export
    /// (`X_extra.f32`, `id_tokens.u16`, `id_offsets.u64`, `vocab.tsv`).
    ///
    /// Refuses held-out bases (`22000`, `23000`); builds one shared sorted card
    /// vocabulary across all 64 field decks + 5 capsule decks so `train_field`
    /// and `train_capsule` share identical token IDs.
    #[test]
    #[ignore]
    fn export_a25_probe_extras() {
        use crate::deck_corpus::{decks_from_dir, field_decks, playable_decks};

        let set = std::env::var("EX_SET").expect("set EX_SET to field or capsule");
        let in_dirs = std::env::var("EX_IN_DIR").expect("set EX_IN_DIR");
        let out_dir = std::env::var("EX_OUT_DIR").expect("set EX_OUT_DIR");
        let expected_base: u64 = std::env::var("EX_EXPECTED_BASE")
            .expect("set EX_EXPECTED_BASE (20000 or 21000 only)")
            .parse()
            .expect("EX_EXPECTED_BASE must be a u64");
        assert!(
            expected_base == 20000 || expected_base == 21000,
            "Probe 2B refuses held-out or unknown base {expected_base} (allowed: 20000, 21000)"
        );
        let expected_pimc = std::env::var("EX_EXPECTED_PIMC")
            .unwrap_or_else(|_| "pimc 16/160/10".to_string());
        let stride: usize = match std::env::var("EX_STRIDE") {
            Err(std::env::VarError::NotPresent) => 4,
            Ok(s) => s.parse().unwrap_or_else(|_| panic!("EX_STRIDE={s:?} is not a valid usize")),
            Err(e) => panic!("failed reading EX_STRIDE: {e}"),
        };

        let reg = arcana_cards::build_catalog();
        // Always load BOTH field and capsule decklists so the shared vocabulary is identical.
        let kaggle_dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
        let loaded = decks_from_dir(&Path::new(&kaggle_dir).join("PI"), "PI", &reg)
            .expect("read KAGGLE_DECKS");
        let manifest = std::fs::read_to_string(
            std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"),
        )
        .expect("read CORPUS_MANIFEST");
        let f_decks: Vec<Vec<CardId>> = field_decks(playable_decks(&loaded, 60, 60), &manifest)
            .unwrap_or_else(|why| panic!("the manifest's field cannot be played: {why}"))
            .into_iter()
            .map(|d| d.cards)
            .collect();
        let cap_dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR");
        let c_decks: Vec<Vec<CardId>> = decks_from_dir(&cap_dir, "PI", &reg)
            .expect("read CAPSULE_DIR")
            .into_iter()
            .filter(|d| d.is_playable(60, 60))
            .map(|d| d.to_deck().cards)
            .collect();
        assert_eq!(c_decks.len(), 5, "expected 5 capsule decks");

        let (vocab_entries, vocab_index) = build_sorted_card_vocab(&[&f_decks, &c_decks], &reg);
        let decks: &[Vec<CardId>] = match set.as_str() {
            "field" => &f_decks,
            "capsule" => &c_decks,
            other => panic!("EX_SET {other}: expected field or capsule"),
        };

        let mut files: Vec<PathBuf> = Vec::new();
        for dir in in_dirs.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let verified = list_verified_tsv_shards(Path::new(dir))
                .unwrap_or_else(|e| panic!("verify shards in {dir}: {e}"));
            files.extend(verified);
        }
        assert!(!files.is_empty(), "no verified .tsv shards found in {in_dirs}");

        let stats = export_probe2b_extras(
            &files,
            &out_dir,
            decks,
            &vocab_entries,
            &vocab_index,
            &reg,
            stride,
            true,
            Some(expected_base),
            Some(expected_pimc.as_str()),
        )
        .expect("probe2b export failed");
        println!(
            "exported_probe2b set={set} base={expected_base} files={} games={} rows={} vocab_len={} total_tokens={} avg_toks={:.2} out={out_dir}",
            files.len(),
            stats.games,
            stats.rows,
            stats.vocab_len,
            stats.total_tokens,
            stats.total_tokens as f64 / (stats.rows.max(1) as f64),
        );
    }

    /// CLI-style runner for exporting real teacher-corpus TSV shards once R36
    /// is ruled.
    ///
    /// Env vars:
    /// - `EX_SET`: `field` or `capsule`
    /// - `EX_IN_DIR`: directory (or comma-separated directories) containing verified `.tsv` + `.tsv.ok` shards
    /// - `EX_OUT_DIR`: output directory for `X.f32`, `y.f32`, `game_idx.u32`, `is_mover.u8`, `perspective.u8`, `games.tsv`
    /// - `EX_EXPECTED_BASE`: required expected `cfg` base (e.g. `20000`, `21000`, `22000`, `23000`)
    /// - `EX_EXPECTED_PIMC`: optional expected `cfg` budget token (default `"pimc 16/160/10"`)
    /// - `EX_STRIDE`: lab stride per game (default `4`, A2.3's 1-in-4 sampling)
    /// - `KAGGLE_DECKS` + `CORPUS_MANIFEST` (for `field`) or `CAPSULE_DIR` (for `capsule`)
    #[test]
    #[ignore]
    fn export_teacher_corpus_features() {
        use crate::deck_corpus::{decks_from_dir, field_decks, playable_decks};

        let set = std::env::var("EX_SET").expect("set EX_SET to field or capsule");
        let in_dirs = std::env::var("EX_IN_DIR").expect("set EX_IN_DIR");
        let out_dir = std::env::var("EX_OUT_DIR").expect("set EX_OUT_DIR");
        let expected_base: u64 = std::env::var("EX_EXPECTED_BASE")
            .expect("set EX_EXPECTED_BASE (e.g. 20000, 21000, 22000, 23000)")
            .parse()
            .expect("EX_EXPECTED_BASE must be a u64");
        let expected_pimc = std::env::var("EX_EXPECTED_PIMC")
            .unwrap_or_else(|_| "pimc 16/160/10".to_string());
        let expected_model_sha: Option<String> = match std::env::var("EX_EXPECTED_MODEL_SHA") {
            Err(std::env::VarError::NotPresent) => None,
            Ok(s) => {
                let t = s.trim().to_ascii_lowercase();
                assert!(
                    t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()),
                    "EX_EXPECTED_MODEL_SHA must be 64 hex chars, got {s:?}"
                );
                Some(t)
            }
            Err(e) => panic!("failed reading EX_EXPECTED_MODEL_SHA: {e}"),
        };
        let emit_selfplay_sidecars = expected_pimc == "pimc none";
        let stride: usize = match std::env::var("EX_STRIDE") {
            Err(std::env::VarError::NotPresent) => 4,
            Ok(s) => s.parse().unwrap_or_else(|_| panic!("EX_STRIDE={s:?} is not a valid usize")),
            Err(e) => panic!("failed reading EX_STRIDE: {e}"),
        };
        let encoder: LeafEncoderKind = match std::env::var("EX_ENCODER") {
            Err(std::env::VarError::NotPresent) => LeafEncoderKind::BasicE2Printed,
            Ok(s) => LeafEncoderKind::from_tag(&s).unwrap_or_else(|e| panic!("EX_ENCODER: {e}")),
            Err(e) => panic!("failed reading EX_ENCODER: {e}"),
        };

        let reg = arcana_cards::build_catalog();
        let decks: Vec<Vec<CardId>> = match set.as_str() {
            "field" => {
                let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
                let loaded = decks_from_dir(&Path::new(&dir).join("PI"), "PI", &reg).expect("read KAGGLE_DECKS");
                let manifest = std::fs::read_to_string(std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"))
                    .expect("read CORPUS_MANIFEST");
                field_decks(playable_decks(&loaded, 60, 60), &manifest)
                    .unwrap_or_else(|why| panic!("the manifest's field cannot be played: {why}"))
                    .into_iter().map(|d| d.cards).collect()
            }
            "capsule" => {
                let dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR");
                let playable: Vec<_> = decks_from_dir(&dir, "PI", &reg).expect("read CAPSULE_DIR")
                    .into_iter().filter(|d| d.is_playable(60, 60)).map(|d| d.to_deck()).collect();
                assert_eq!(playable.len(), 5, "expected 5 capsule decks");
                playable.into_iter().map(|d| d.cards).collect()
            }
            other => panic!("EX_SET {other}: expected field or capsule"),
        };

        let mut files: Vec<PathBuf> = Vec::new();
        for dir in in_dirs.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let verified = list_verified_tsv_shards(Path::new(dir))
                .unwrap_or_else(|e| panic!("verify shards in {dir}: {e}"));
            files.extend(verified);
        }
        assert!(!files.is_empty(), "no verified .tsv shards found in {in_dirs}");

        let stats = export_corpus_files_with_options(
            &files,
            &out_dir,
            &decks,
            &reg,
            stride,
            true,
            Some(expected_base),
            Some(expected_pimc.as_str()),
            encoder,
            expected_model_sha.as_deref(),
            emit_selfplay_sidecars,
        )
        .expect("export failed");
        println!(
            "exported set={set} base={expected_base} pimc={expected_pimc:?} selfplay={emit_selfplay_sidecars} encoder={} dim={} files={} games={} total_labs={} sampled_labs={} rows={} out={out_dir}",
            encoder.meta_tag(), encoder.dim(), files.len(), stats.games, stats.total_labs, stats.sampled_labs, stats.rows
        );
    }

    #[test]
    fn export_selfplay_corpus_emits_burst_phase_preserves_phase2_and_validates() {
        use crate::search::{RandomStatePolicy, StatePolicy};

        let reg = arcana_cards::build_catalog();
        let deck = crate::deckeval::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];
        let tmp = std::env::temp_dir().join(format!("arcana_selfplay_export_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tsv = tmp.join("sp.tsv");
        let sha = "a".repeat(64);

        // Write a 2-game synthetic self-play TSV (game 0 pure, game 1 burst at d_start=5, len=10)
        // with lab rows on every multi-action decision plus forced handover at dec=15.
        {
            let mut f = File::create(&tsv).unwrap();
            writeln!(
                f,
                "cfg\tcorpus\tfield\tbase 29000\treps 0..2\tshard 0/1\tstride 1\tpimc none\tgame_secs 900\tvmc 6/25/10 learned_sampled\tencoder basic_e3\tmodel_sha {sha}\tburst rep>=1/len=10/max=1110\tdecks 2\tgames 2"
            )
            .unwrap();
            for (rep, bstart) in [(0u64, None::<usize>), (1u64, Some(5usize))] {
                let seed = 91_000 + rep;
                let key = format!("field:0:{rep}");
                match bstart {
                    None => writeln!(f, "game\t{key}\t0\t1\t{seed}\t1\t2\tburst_start=-").unwrap(),
                    Some(d) => writeln!(f, "game\t{key}\t0\t1\t{seed}\t1\t2\tburst_start={d}").unwrap(),
                }
                let mut p0 = RandomStatePolicy::new(seed ^ 1);
                let mut p1 = RandomStatePolicy::new(seed ^ 2);
                let (mut s, mut yld) = new_game(decks.clone(), &reg, seed);
                let mut acts = Vec::new();
                let (ending, winner) = loop {
                    match yld {
                        EngineYield::GameOver(GameResult::Win(w)) => break ("win", w.to_string()),
                        EngineYield::GameOver(_) => break ("draw", "-".to_string()),
                        EngineYield::PendingDecision { player, legal_actions, .. } => {
                            if legal_actions.is_empty() {
                                break ("stuck", "-".to_string());
                            }
                            if acts.len() >= 45 {
                                break ("cap", "-".to_string());
                            }
                            let dec = acts.len();
                            let phase: u8 = match bstart {
                                None => 0,
                                Some(d) => {
                                    if dec < d { 4 }
                                    else if dec < d + 10 { 1 }
                                    else if dec == d + 10 { 2 }
                                    else { 3 }
                                }
                            };
                            let a = if player == 0 {
                                p0.choose(&s, &reg, player, &legal_actions)
                            } else {
                                p1.choose(&s, &reg, player, &legal_actions)
                            };
                            let chosen = legal_actions.iter().position(|x| *x == a).unwrap();
                            if phase == 2 || legal_actions.len() > 1 {
                                let (vs, score) = if phase == 1 || legal_actions.len() <= 1 {
                                    (0u8, 0.0f32)
                                } else {
                                    (1u8, 0.25f32)
                                };
                                writeln!(
                                    f,
                                    "lab\t{key}\t{dec}\t{player}\t{}\t{}\t{chosen}\t{score:.4}\tvsearch={vs};phase={phase}",
                                    s.turn.turn_number,
                                    legal_actions.len()
                                )
                                .unwrap();
                            }
                            acts.push(chosen);
                            (s, yld) = step(s, a, &reg);
                        }
                    }
                };
                let list: Vec<String> = acts.iter().map(|i| i.to_string()).collect();
                writeln!(f, "end\t{key}\t{}\t{ending}\t{winner}\t0.01\t{}", acts.len(), list.join(",")).unwrap();
            }
        }

        // Export with lab_stride=7 (odd stride) and verify phase=2 is still preserved!
        let out = tmp.join("out");
        let stats = export_corpus_files_with_options(
            &[&tsv],
            &out,
            &decks,
            &reg,
            7,
            true,
            Some(29000),
            Some("pimc none"),
            LeafEncoderKind::BasicE3,
            Some(sha.as_str()),
            true,
        )
        .expect("selfplay export succeeds");
        assert_eq!(stats.games, 2);
        let bp = std::fs::read(out.join("burst_phase.u8")).unwrap();
        let hv = std::fs::read(out.join("has_vsearch.u8")).unwrap();
        assert_eq!(bp.len(), stats.rows as usize);
        assert_eq!(hv.len(), stats.rows as usize);
        // Exactly 2 rows (mover + opponent) for the single phase-2 handover!
        assert_eq!(bp.iter().filter(|&&b| b == 2).count(), 2, "phase-2 handover must never be thinned");
        assert!(bp.iter().any(|&b| b == 0), "expected pure rows (phase 0)");
        // Every phase-1 row must have has_vsearch=0.
        for (&b, &v) in bp.iter().zip(&hv) {
            assert!(v <= 1 && b <= 4);
            if b == 1 {
                assert_eq!(v, 0);
            }
        }
        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["base"], 29000);
        assert_eq!(meta["pimc"], "pimc none");
        assert_eq!(meta["model_sha"], sha);
        assert_eq!(meta["has_burst_phase"], true);
        assert_eq!(meta["has_vsearch"], true);
        assert_eq!(meta["encoder"], "basic_e3");
        assert_eq!(meta["dim"], BASIC_E3_DIM_TWO_PLAYERS);

        // Wrong expected_model_sha must fail loudly.
        let wrong_sha = "b".repeat(64);
        let err = export_corpus_files_with_options(
            &[&tsv],
            tmp.join("bad_sha"),
            &decks,
            &reg,
            7,
            true,
            Some(29000),
            Some("pimc none"),
            LeafEncoderKind::BasicE3,
            Some(wrong_sha.as_str()),
            true,
        )
        .unwrap_err();
        assert!(err.contains("model_sha"), "unexpected err: {err}");

        // Tampering with phase= on a lab row must fail cross-check against burst_start/len.
        let bad_phase = tmp.join("bad_phase.tsv");
        let txt = std::fs::read_to_string(&tsv).unwrap();
        std::fs::write(&bad_phase, txt.replacen("phase=2", "phase=3", 1)).unwrap();
        let err = export_corpus_files_with_options(
            &[&bad_phase],
            tmp.join("bad_phase_out"),
            &decks,
            &reg,
            7,
            true,
            Some(29000),
            Some("pimc none"),
            LeafEncoderKind::BasicE3,
            Some(sha.as_str()),
            true,
        )
        .unwrap_err();
        assert!(err.contains("burst_phase=3 != expected 2"), "unexpected err: {err}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wave_tracker_accepts_disjoint_subshards_and_rejects_overlap_or_gap() {
        let p = Path::new("dummy.tsv");
        // Split shard 1/2 into two disjoint sub-shards 1/4 and 3/4, alongside parent 0/2.
        let mut wt = WaveTracker::default();
        for (sh, g) in [("shard 0/2", 5u64), ("shard 1/4", 3u64), ("shard 3/4", 2u64)] {
            let fields = ["cfg", "corpus", "field", "reps 0..16", sh, "games 10"];
            let wk = wt.record_cfg(p, 1, &fields).unwrap().unwrap();
            wt.add_games(&wk, g);
        }
        wt.verify_complete().expect("exact sub-shard partition should pass");

        // Missing sub-shard 3/4 must fail.
        let mut wt_gap = WaveTracker::default();
        for (sh, g) in [("shard 0/2", 5u64), ("shard 1/4", 5u64)] {
            let fields = ["cfg", "corpus", "field", "reps 0..16", sh, "games 10"];
            let wk = wt_gap.record_cfg(p, 1, &fields).unwrap().unwrap();
            wt_gap.add_games(&wk, g);
        }
        let err = wt_gap.verify_complete().unwrap_err();
        assert!(err.contains("incomplete wave") && err.contains("3/4 shards"), "unexpected err: {err}");

        // Overlapping parent 1/2 + sub-shard 1/4 must fail.
        let mut wt_ov = WaveTracker::default();
        for (sh, g) in [("shard 0/2", 4u64), ("shard 1/2", 4u64), ("shard 1/4", 2u64)] {
            let fields = ["cfg", "corpus", "field", "reps 0..16", sh, "games 10"];
            let wk = wt_ov.record_cfg(p, 1, &fields).unwrap().unwrap();
            wt_ov.add_games(&wk, g);
        }
        let err = wt_ov.verify_complete().unwrap_err();
        assert!(err.contains("overlapping shard coverage"), "unexpected err: {err}");
    }
}
