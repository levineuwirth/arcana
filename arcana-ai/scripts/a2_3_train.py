#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""a2_3_train.py — A2.3 PyTorch AdamW trainer & AWGT v1 exporter.

Implements the fixed training recipe registered in
`Arcana A2.3 pre-registration (2026-12-08)`:
  - Models: logistic regression (`123 -> 1`) and 1-hidden-layer MLP
    (`123 -> 128 -> 1`, ReLU hidden, sigmoid output), soft BCE loss.
  - Optimizer: mini-batch AdamW (`batch_size=1024`, `lr=1e-3`, `weight_decay=1e-4`).
  - Internal validation (Option A): carved by game from the tail of the training
    bases (`field r in 30..=31`, `capsule r in 938..=999`), excluded from all
    nested training subsets and from feature standardization.
  - Stopping rule: early stopping on internal-validation BCE (`patience=5`,
    `min_delta=1e-4`, `max_epochs=50`, `min_steps=500`), restoring best val state.
  - Export: `AWGT` v1 little-endian binary format loaded directly by
    `ProjectedMlpValue` / `ProjectedLinearValue` in Rust.

Usage (via uv, no global torch install required):
  uv run --no-project --with torch --with numpy python -I arcana-ai/scripts/a2_3_train.py smoke
  uv run --no-project --with torch --with numpy python -I arcana-ai/scripts/a2_3_train.py parity-fixture --out /tmp/parity
  uv run --no-project --with torch --with numpy python -I arcana-ai/scripts/a2_3_train.py train \\
      --field-dir <exported_field> [--capsule-dir <exported_capsule>] \\
      --model mlp --hidden 128 --n-field-games 16000 --seed 0 --out model.awgt
"""

import argparse
import csv
import json
import math
import struct
import tempfile
from collections.abc import Sequence
from pathlib import Path

import numpy as np
import torch
from torch import nn

DIM = 123
DIM_E3_EXTRA = 44
DIM_E3 = DIM + DIM_E3_EXTRA
STD_FLOOR = 0.05  # natural floor for BasicE2/BasicE3 features in [-1, 1]
AWGT_MAGIC = b"AWGT"
AWGT_VERSION = 1
AWGT_VERSION_V2 = 2
AWGT_KIND_LINEAR = 1
AWGT_KIND_MLP = 2
ACT_NONE = 0
ACT_TANH = 1
ACT_RELU = 2
ENCODER_CODES = {"printed_pt": 1, "computed_pt": 2, "basic_e3": 3}
ENCODER_META_TAGS = {
    "printed_pt": "basic_e2_printed_pt",
    "computed_pt": "basic_e2_computed_pt",
    "basic_e3": "basic_e3",
}
ENCODER_DIMS = {"printed_pt": DIM, "computed_pt": DIM, "basic_e3": DIM_E3}

# Registered internal validation boundaries (Arcana A2.3 pre-registration 2026-12-08).
FIELD_ACTIVE_MAX_REP = 29       # r = 0..=29 active (60,480 games); r = 30..=31 internal val (4,032)
CAPSULE_ACTIVE_MAX_REP = 937    # r = 0..=937 active (4,690 games); r = 938..=999 internal val (310)
FIELD_ACTIVE_TOTAL = 60480
CAPSULE_ACTIVE_TOTAL = 4690
SUBSET_ORDER_SEED = 20261208


# ---------------------------------------------------------------------------
# AWGT v1 binary format
# ---------------------------------------------------------------------------

def save_awgt_linear(
    path: Path,
    means: np.ndarray,
    stds: np.ndarray,
    weights: np.ndarray,
    bias: float,
    encoder: str = "printed_pt",
    awgt_version: int = AWGT_VERSION_V2,
) -> None:
    d = ENCODER_DIMS[encoder]
    means = np.asarray(means, dtype="<f4").reshape(d)
    stds = np.asarray(stds, dtype="<f4").reshape(d)
    weights = np.asarray(weights, dtype="<f4").reshape(d)
    bias_arr = np.asarray([bias], dtype="<f4")
    if awgt_version == AWGT_VERSION:
        if encoder != "printed_pt":
            raise ValueError("AWGT v1 supports printed_pt only; use AWGT v2 for computed_pt/basic_e3")
        header = struct.pack("<4sIIIII", AWGT_MAGIC, AWGT_VERSION, AWGT_KIND_LINEAR, ACT_NONE, d, 0)
    elif awgt_version == AWGT_VERSION_V2:
        enc_code = ENCODER_CODES[encoder]
        header = struct.pack("<4sIIIIII", AWGT_MAGIC, AWGT_VERSION_V2, AWGT_KIND_LINEAR, ACT_NONE, d, 0, enc_code)
    else:
        raise ValueError(f"unsupported AWGT version {awgt_version}")
    with open(path, "wb") as f:
        f.write(header)
        f.write(means.tobytes())
        f.write(stds.tobytes())
        f.write(weights.tobytes())
        f.write(bias_arr.tobytes())


def save_awgt_mlp(
    path: Path,
    means: np.ndarray,
    stds: np.ndarray,
    w1: np.ndarray,
    b1: np.ndarray,
    w2: np.ndarray,
    b2: float,
    activation: int = ACT_RELU,
    encoder: str = "printed_pt",
    awgt_version: int = AWGT_VERSION_V2,
) -> None:
    expected_d = ENCODER_DIMS[encoder]
    w1 = np.asarray(w1, dtype="<f4")
    h, d = w1.shape
    assert d == expected_d, f"expected input dim {expected_d} for {encoder}, got {d}"
    means = np.asarray(means, dtype="<f4").reshape(d)
    stds = np.asarray(stds, dtype="<f4").reshape(d)
    b1 = np.asarray(b1, dtype="<f4").reshape(h)
    w2 = np.asarray(w2, dtype="<f4").reshape(h)
    b2_arr = np.asarray([b2], dtype="<f4")
    if awgt_version == AWGT_VERSION:
        if encoder != "printed_pt":
            raise ValueError("AWGT v1 supports printed_pt only; use AWGT v2 for computed_pt/basic_e3")
        header = struct.pack("<4sIIIII", AWGT_MAGIC, AWGT_VERSION, AWGT_KIND_MLP, activation, d, h)
    elif awgt_version == AWGT_VERSION_V2:
        enc_code = ENCODER_CODES[encoder]
        header = struct.pack("<4sIIIIII", AWGT_MAGIC, AWGT_VERSION_V2, AWGT_KIND_MLP, activation, d, h, enc_code)
    else:
        raise ValueError(f"unsupported AWGT version {awgt_version}")
    with open(path, "wb") as f:
        f.write(header)
        f.write(means.tobytes())
        f.write(stds.tobytes())
        f.write(w1.tobytes())
        f.write(b1.tobytes())
        f.write(w2.tobytes())
        f.write(b2_arr.tobytes())


# ---------------------------------------------------------------------------
# Models
# ---------------------------------------------------------------------------

class LinearLeaf(nn.Module):
    def __init__(self, d: int = DIM):
        super().__init__()
        self.d = d
        self.fc = nn.Linear(d, 1)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.fc(x).squeeze(-1)


class ReluMlpLeaf(nn.Module):
    def __init__(self, d: int = DIM, hidden: int = 128, dropout: float = 0.0):
        super().__init__()
        self.d = d
        self.fc1 = nn.Linear(d, hidden)
        self.act = nn.ReLU()
        self.drop = nn.Dropout(p=dropout)
        self.fc2 = nn.Linear(hidden, 1)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.fc2(self.drop(self.act(self.fc1(x)))).squeeze(-1)


# ---------------------------------------------------------------------------
# Exported corpus memmap reader
# ---------------------------------------------------------------------------

class ExportedSplit:
    """Memory-mapped view over a directory produced by `corpus_export.rs`.

    Supports both native `(N, dim)` `X.f32` exports (`dim=123` or `dim=167`)
    and `basic_e3` assembled on-the-fly from a `computed_pt` base directory
    (`dim=123`) plus a row-aligned Probe 2B `extra_dir` (`X_extra.f32`, `44`).
    """

    def __init__(self, directory: Path, dim: int = DIM, extra_dir: Path | None = None):
        self.dir = directory
        self.extra_dir = extra_dir
        self.dim = dim
        self.games: list[dict] = []
        with open(directory / "games.tsv", encoding="utf-8") as f:
            for row in csv.DictReader(f, delimiter="\t"):
                self.games.append({
                    "game_idx": int(row["game_idx"]),
                    "key": row["key"],
                    "set": row["set"],
                    "pair_or_deck": int(row["pair_or_deck"]),
                    "rep": int(row["rep"]),
                    "ending": row["ending"],
                    "winner": row["winner"],
                    "n_rows": int(row["n_rows"]),
                })
        n_rows = sum(g["n_rows"] for g in self.games)
        base_dim = DIM if extra_dir is not None else dim

        def _checked_memmap(path: Path, dtype: str, shape: tuple[int, ...]) -> np.memmap:
            expected_bytes = int(np.prod(shape)) * np.dtype(dtype).itemsize
            actual_bytes = path.stat().st_size
            if actual_bytes != expected_bytes:
                raise ValueError(
                    f"{path}: size {actual_bytes} bytes != expected {expected_bytes} for shape={shape} dtype={dtype}"
                )
            return np.memmap(path, dtype=dtype, mode="r", shape=shape)

        self.X = _checked_memmap(directory / "X.f32", "<f4", (n_rows, base_dim))
        self.X_extra = (
            _checked_memmap(extra_dir / "X_extra.f32", "<f4", (n_rows, DIM_E3_EXTRA))
            if extra_dir is not None
            else None
        )
        if extra_dir is not None:
            assert dim == DIM_E3, f"extra_dir requires dim={DIM_E3}, got {dim}"
        self.y = _checked_memmap(directory / "y.f32", "<f4", (n_rows,))
        self.game_idx = _checked_memmap(directory / "game_idx.u32", "<u4", (n_rows,))
        persp_path = directory / "perspective.u8"
        self.perspective = (
            _checked_memmap(persp_path, "uint8", (n_rows,))
            if persp_path.is_file()
            else None
        )
        bp_path = directory / "burst_phase.u8"
        self.burst_phase = (
            _checked_memmap(bp_path, "uint8", (n_rows,))
            if bp_path.is_file()
            else None
        )
        hv_path = directory / "has_vsearch.u8"
        self.has_vsearch = (
            _checked_memmap(hv_path, "uint8", (n_rows,))
            if hv_path.is_file()
            else None
        )
        self.n_rows = n_rows

    def all_features(self) -> np.ndarray:
        if self.X_extra is None:
            return np.array(self.X, dtype=np.float32)
        out = np.empty((self.n_rows, DIM_E3), dtype=np.float32)
        out[:, :DIM] = self.X
        out[:, DIM:] = self.X_extra
        return out

    def _p0_outcomes(self) -> tuple[np.ndarray, np.ndarray]:
        """Return `(p0_outcome, is_non_win)` arrays indexed by `game_idx`."""
        n_games = len(self.games)
        p0 = np.empty(n_games, dtype=np.float32)
        non_win = np.zeros(n_games, dtype=bool)
        for g in self.games:
            gi = g["game_idx"]
            if g["ending"] == "win":
                if g["winner"] == "0":
                    p0[gi] = 1.0
                elif g["winner"] == "1":
                    p0[gi] = 0.0
                else:
                    raise ValueError(f"{self.dir}: game {g['key']} has ending=win with invalid winner={g['winner']!r}")
            else:
                p0[gi] = 0.5
                non_win[gi] = True
        return p0, non_win

    def all_targets(self, target: str = "y16") -> np.ndarray:
        if target == "y16":
            return np.array(self.y, dtype=np.float32)
        if target == "winner":
            if self.perspective is None:
                raise ValueError(f"{self.dir}: missing perspective.u8 required for target=winner")
            persp = np.asarray(self.perspective)
            if np.any((persp != 0) & (persp != 1)):
                raise ValueError(f"{self.dir}: perspective.u8 contains values outside {{0, 1}}")
            p0, _ = self._p0_outcomes()
            g_p0 = p0[self.game_idx]
            return np.where(persp == 0, g_p0, 1.0 - g_p0).astype(np.float32)
        raise ValueError(f"unknown target {target!r} (expected 'y16' or 'winner')")

    def count_non_win_games(self, game_ids: np.ndarray) -> int:
        _, non_win = self._p0_outcomes()
        return int(non_win[game_ids].sum()) if len(game_ids) > 0 else 0

    def count_endings(self, game_ids: np.ndarray) -> dict[str, int]:
        counts = {"win": 0, "draw": 0, "cap": 0, "wall": 0, "stuck": 0, "other": 0}
        if len(game_ids) == 0:
            return counts
        id_set = {int(i) for i in game_ids.tolist()}
        for g in self.games:
            if g["game_idx"] in id_set:
                e = g["ending"]
                counts[e if e in counts else "other"] += 1
        return counts

    def rows_for_games(
        self,
        game_ids: np.ndarray,
        target: str = "y16",
        exclude_burst_phases: tuple[int, ...] = (),
        only_burst_phases: tuple[int, ...] | None = None,
        vsearch_alpha: float = 0.0,
    ) -> tuple[np.ndarray, np.ndarray]:
        if not (0.0 <= vsearch_alpha <= 1.0):
            raise ValueError(f"vsearch_alpha must be in [0, 1], got {vsearch_alpha}")
        if len(game_ids) == 0:
            return np.empty((0, self.dim), dtype=np.float32), np.empty((0,), dtype=np.float32)
        mask = np.isin(self.game_idx, game_ids)
        if only_burst_phases is not None:
            if self.burst_phase is None:
                raise ValueError(f"{self.dir}: missing burst_phase.u8 required for only_burst_phases")
            mask &= np.isin(self.burst_phase, np.array(only_burst_phases, dtype=np.uint8))
        if exclude_burst_phases:
            if self.burst_phase is None:
                raise ValueError(f"{self.dir}: missing burst_phase.u8 required for exclude_burst_phases")
            mask &= ~np.isin(self.burst_phase, np.array(exclude_burst_phases, dtype=np.uint8))
        n_sel = int(mask.sum())
        if n_sel == 0:
            return np.empty((0, self.dim), dtype=np.float32), np.empty((0,), dtype=np.float32)
        if self.X_extra is None:
            x_sel = np.array(self.X[mask], dtype=np.float32)
        else:
            x_sel = np.empty((n_sel, DIM_E3), dtype=np.float32)
            # Copy via contiguous runs to avoid huge random-index allocations on memmap.
            padded = np.concatenate(([False], mask, [False]))
            diff = np.diff(padded.astype(np.int8))
            starts = np.flatnonzero(diff == 1)
            ends = np.flatnonzero(diff == -1)
            cur = 0
            for rs, re in zip(starts, ends):
                cnt = int(re - rs)
                x_sel[cur:cur + cnt, :DIM] = self.X[rs:re]
                x_sel[cur:cur + cnt, DIM:] = self.X_extra[rs:re]
                cur += cnt
            assert cur == n_sel
        if target == "y16":
            return x_sel, np.array(self.y[mask], dtype=np.float32)
        if target == "winner":
            if self.perspective is None:
                raise ValueError(f"{self.dir}: missing perspective.u8 required for target=winner")
            persp = np.asarray(self.perspective[mask])
            if np.any((persp != 0) & (persp != 1)):
                raise ValueError(f"{self.dir}: perspective.u8 contains values outside {{0, 1}}")
            p0, _ = self._p0_outcomes()
            g_p0 = p0[self.game_idx[mask]]
            y_sel = np.where(persp == 0, g_p0, 1.0 - g_p0).astype(np.float32)
            if vsearch_alpha > 0.0:
                if self.has_vsearch is None:
                    raise ValueError(f"{self.dir}: missing has_vsearch.u8 required for vsearch_alpha > 0")
                hv = np.asarray(self.has_vsearch[mask])
                vs = np.asarray(self.y[mask], dtype=np.float32)
                y_sel = np.where(
                    hv == 1,
                    (1.0 - vsearch_alpha) * y_sel + vsearch_alpha * vs,
                    y_sel,
                ).astype(np.float32)
            return x_sel, y_sel
        raise ValueError(f"unknown target {target!r} (expected 'y16' or 'winner')")

    def count_phase_rows(self, game_ids: np.ndarray) -> dict[str, int]:
        if self.burst_phase is None or len(game_ids) == 0:
            return {}
        mask = np.isin(self.game_idx, game_ids)
        bp = np.asarray(self.burst_phase[mask])
        return {str(p): int(np.sum(bp == p)) for p in range(5)}


def validate_extra_sidecar_meta(base_meta: dict, extra_dir: Path) -> dict:
    """Verify `probe_meta.json` in `extra_dir` aligns 1-to-1 with `base_meta`."""
    pmeta_path = extra_dir / "probe_meta.json"
    if not pmeta_path.is_file():
        raise ValueError(f"{extra_dir}: missing sidecar metadata {pmeta_path}")
    pmeta = json.loads(pmeta_path.read_text(encoding="utf-8"))
    for key in ("set", "base", "pimc", "lab_stride", "both_perspectives", "games", "rows"):
        if pmeta.get(key) != base_meta.get(key):
            raise ValueError(
                f"{pmeta_path}: {key}={pmeta.get(key)!r} != base meta {base_meta.get(key)!r}"
            )
    if pmeta.get("extra_dim") != DIM_E3_EXTRA:
        raise ValueError(f"{pmeta_path}: extra_dim={pmeta.get('extra_dim')!r} != {DIM_E3_EXTRA}")
    return pmeta


def validate_export_meta(
    directory: Path,
    expected_set: str,
    expected_base: int,
    expected_pimc: str = "pimc 16/160/10",
    expected_stride: int = 4,
    expected_both_perspectives: bool = True,
    expected_encoder: str | None = None,
    expected_model_sha: str | None = None,
    require_burst_phase: bool = False,
) -> dict:
    """Verify `meta.json` written by `corpus_export.rs` so held-out, wrong-budget,
    or wrong-encoder exports can never be passed silently as training data."""
    meta_path = directory / "meta.json"
    if not meta_path.is_file():
        raise ValueError(f"{directory}: missing provenance metadata {meta_path}")
    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    if meta.get("set") != expected_set:
        raise ValueError(f"{meta_path}: set={meta.get('set')!r} != expected {expected_set!r}")
    if meta.get("base") != expected_base:
        raise ValueError(f"{meta_path}: base={meta.get('base')!r} != expected {expected_base!r}")
    if meta.get("pimc") != expected_pimc:
        raise ValueError(f"{meta_path}: pimc={meta.get('pimc')!r} != expected {expected_pimc!r}")
    if meta.get("lab_stride") != expected_stride:
        raise ValueError(f"{meta_path}: lab_stride={meta.get('lab_stride')!r} != expected {expected_stride!r}")
    if meta.get("both_perspectives") != expected_both_perspectives:
        raise ValueError(
            f"{meta_path}: both_perspectives={meta.get('both_perspectives')!r} != expected {expected_both_perspectives!r}"
        )
    if expected_encoder is not None:
        exp_tag = ENCODER_META_TAGS[expected_encoder]
        got_tag = meta.get("encoder")
        if expected_encoder == "printed_pt":
            # Legacy A2.3 exports pre-date the `encoder` field and used printed_pt.
            if got_tag is not None and got_tag != exp_tag:
                raise ValueError(f"{meta_path}: encoder={got_tag!r} != expected {exp_tag!r}")
        else:
            if got_tag != exp_tag:
                raise ValueError(f"{meta_path}: encoder={got_tag!r} != expected {exp_tag!r}")
    if expected_model_sha is not None:
        got_sha = meta.get("model_sha")
        if got_sha != expected_model_sha:
            raise ValueError(f"{meta_path}: model_sha={got_sha!r} != expected {expected_model_sha!r}")
    if require_burst_phase and meta.get("has_burst_phase") is not True:
        raise ValueError(f"{meta_path}: missing has_burst_phase=true for selfplay export")
    return meta


def parse_rep_ranges(spec: str | None) -> list[tuple[int, int]]:
    """Parse comma-separated half-open rep intervals like '0..6,8..14' (or 'none'/'' for empty)."""
    if spec is None:
        return []
    s = spec.strip().lower()
    if not s or s == "none":
        return []
    ranges: list[tuple[int, int]] = []
    for tok in s.split(","):
        tok = tok.strip()
        if not tok:
            continue
        if ".." not in tok:
            raise ValueError(f"bad rep range {tok!r}: expected start..end")
        lo_s, hi_s = tok.split("..", 1)
        lo, hi = int(lo_s), int(hi_s)
        if lo < 0 or hi <= lo:
            raise ValueError(f"invalid rep range {tok!r}: require 0 <= start < end")
        ranges.append((lo, hi))
    ranges.sort()
    for (a_lo, a_hi), (b_lo, b_hi) in zip(ranges, ranges[1:]):
        if b_lo < a_hi:
            raise ValueError(f"overlapping rep ranges {a_lo}..{a_hi} and {b_lo}..{b_hi}")
    return ranges


def _reps_set(ranges: Sequence[tuple[int, int]]) -> set[int]:
    out: set[int] = set()
    for lo, hi in ranges:
        out.update(range(lo, hi))
    return out


def _game_ids_in_reps(games: list[dict], ranges: Sequence[tuple[int, int]], label: str) -> np.ndarray:
    if not ranges:
        return np.empty(0, dtype=np.uint32)
    wanted = _reps_set(ranges)
    sel = [g for g in games if g["rep"] in wanted]
    found = {g["rep"] for g in sel}
    missing = sorted(wanted - found)
    if missing:
        raise ValueError(f"{label}: requested reps missing from export: {missing[:10]}")
    sel.sort(key=lambda g: (g["pair_or_deck"], g["rep"]))
    keys = [(g["pair_or_deck"], g["rep"]) for g in sel]
    if len(keys) != len(set(keys)):
        raise ValueError(f"{label}: duplicate (pair_or_deck, rep) in selected games")
    return np.array([g["game_idx"] for g in sel], dtype=np.uint32)


def load_awgt(path: Path) -> tuple[nn.Module, np.ndarray, np.ndarray, str]:
    """Load an AWGT v1/v2 checkpoint into a PyTorch module (`eval()` mode) plus `(means, stds, encoder)`."""
    data = path.read_bytes()
    if len(data) < 24 or data[:4] != AWGT_MAGIC:
        raise ValueError(f"{path}: invalid AWGT magic")
    magic, ver, kind, act, d, h = struct.unpack_from("<4sIIIII", data, 0)
    off = 24
    if ver == AWGT_VERSION:
        encoder = "printed_pt"
    elif ver == AWGT_VERSION_V2:
        (enc_code,) = struct.unpack_from("<I", data, off)
        off += 4
        inv_enc = {v: k for k, v in ENCODER_CODES.items()}
        if enc_code not in inv_enc:
            raise ValueError(f"{path}: unknown AWGT v2 encoder code {enc_code}")
        encoder = inv_enc[enc_code]
    else:
        raise ValueError(f"{path}: unsupported AWGT version {ver}")
    if d != ENCODER_DIMS[encoder]:
        raise ValueError(f"{path}: dim {d} != expected {ENCODER_DIMS[encoder]} for {encoder}")

    def read_f32(n: int) -> np.ndarray:
        nonlocal off
        arr = np.frombuffer(data, dtype="<f4", count=n, offset=off).copy()
        off += 4 * n
        return arr

    means = read_f32(d)
    stds = read_f32(d)
    if kind == AWGT_KIND_LINEAR:
        w = read_f32(d)
        b = read_f32(1)
        m: nn.Module = LinearLeaf(d)
        with torch.no_grad():
            m.fc.weight.copy_(torch.from_numpy(w.reshape(1, d)))
            m.fc.bias.copy_(torch.from_numpy(b))
    elif kind == AWGT_KIND_MLP:
        if act != ACT_RELU:
            raise ValueError(f"{path}: load_awgt supports ReLU MLP only (got act={act})")
        w1 = read_f32(h * d).reshape(h, d)
        b1 = read_f32(h)
        w2 = read_f32(h).reshape(1, h)
        b2 = read_f32(1)
        m = ReluMlpLeaf(d, hidden=h, dropout=0.0)
        with torch.no_grad():
            m.fc1.weight.copy_(torch.from_numpy(w1))
            m.fc1.bias.copy_(torch.from_numpy(b1))
            m.fc2.weight.copy_(torch.from_numpy(w2))
            m.fc2.bias.copy_(torch.from_numpy(b2))
    else:
        raise ValueError(f"{path}: unknown AWGT kind {kind}")
    if off != len(data):
        raise ValueError(f"{path}: {len(data) - off} trailing bytes")
    m.eval()
    return m, means, stds, encoder


def select_mixed_train_and_val(
    *,
    onpolicy_field_dir: Path,
    onpolicy_capsule_dir: Path | None,
    onpolicy_field_train_reps: list[tuple[int, int]],
    onpolicy_field_val_reps: list[tuple[int, int]],
    onpolicy_capsule_train_reps: list[tuple[int, int]],
    onpolicy_capsule_val_reps: list[tuple[int, int]],
    a23_field_dir: Path | None = None,
    a23_capsule_dir: Path | None = None,
    extra_a23_field_dir: Path | None = None,
    extra_a23_capsule_dir: Path | None = None,
    a23_field_train_reps: Sequence[tuple[int, int]] = (),
    a23_field_val_reps: Sequence[tuple[int, int]] = ((30, 32),),
    a23_capsule_train_reps: Sequence[tuple[int, int]] = (),
    a23_capsule_val_reps: Sequence[tuple[int, int]] = ((938, 1000),),
    encoder: str = "basic_e3",
    expected_model_sha: str | None = None,
    vsearch_alpha: float = 0.0,
    verify_meta: bool = True,
    allow_unbalanced_field_reps: bool = False,
) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, dict[str, tuple[np.ndarray, np.ndarray]], dict]:
    """A2.5b exact rep-sliced multi-source training + validation builder.

    Combines exact seat-balanced rep slices from A2.3 (`20000`/`21000`) and
    A2.5b on-policy self-play (`29000`/`30000`), excluding `burst_phase == 1`
    (mid-burst) rows from both training and validation. Uses pooled on-policy
    internal validation as the primary `(x_val, y_val)` for early stopping /
    seed selection, and returns per-split / per-phase eval arrays separately.
    """
    dim = ENCODER_DIMS[encoder]
    # Hard error if any training rep slice was requested without supplying its directory.
    if a23_field_train_reps and a23_field_dir is None:
        raise ValueError("a23_field_train_reps specified without --a23-field-dir")
    if a23_capsule_train_reps and a23_capsule_dir is None:
        raise ValueError("a23_capsule_train_reps specified without --a23-capsule-dir")
    if onpolicy_capsule_train_reps and onpolicy_capsule_dir is None:
        raise ValueError("onpolicy_capsule_train_reps specified without --onpolicy-capsule-dir")

    # Field games alternate seat order by rep parity: refuse seat-unbalanced field slices.
    if not allow_unbalanced_field_reps:
        for fname, rlist in (
            ("onpolicy_field_train", onpolicy_field_train_reps),
            ("onpolicy_field_val", onpolicy_field_val_reps),
            ("a23_field_train", a23_field_train_reps),
        ):
            rset = _reps_set(rlist)
            if rset:
                n_even = sum(1 for r in rset if r % 2 == 0)
                n_odd = len(rset) - n_even
                if n_even != n_odd:
                    raise ValueError(
                        f"{fname}: seat-unbalanced field rep slice (even={n_even} != odd={n_odd}); "
                        "field seats swap by rep parity"
                    )

    for name, tr_r, va_r in (
        ("onpolicy_field", onpolicy_field_train_reps, onpolicy_field_val_reps),
        ("onpolicy_capsule", onpolicy_capsule_train_reps, onpolicy_capsule_val_reps),
        ("a23_field", a23_field_train_reps, a23_field_val_reps),
        ("a23_capsule", a23_capsule_train_reps, a23_capsule_val_reps),
    ):
        overlap = _reps_set(tr_r) & _reps_set(va_r)
        if overlap:
            raise ValueError(f"{name}: train/val rep overlap: {sorted(overlap)[:10]}")

    if (extra_a23_field_dir is not None or extra_a23_capsule_dir is not None) and encoder != "basic_e3":
        raise ValueError("--extra-a23-*-dir requires --encoder basic_e3")

    if verify_meta:
        if expected_model_sha is None:
            raise ValueError("expected_model_sha is required when verify_meta=True")
        sha_norm = expected_model_sha.strip().lower()
        if len(sha_norm) != 64 or any(c not in "0123456789abcdef" for c in sha_norm):
            raise ValueError(f"expected_model_sha must be 64 lowercase hex chars, got {expected_model_sha!r}")
        expected_model_sha = sha_norm
        op_f_meta = validate_export_meta(
            onpolicy_field_dir,
            expected_set="field",
            expected_base=29000,
            expected_pimc="pimc none",
            expected_encoder=encoder,
            expected_model_sha=expected_model_sha,
            require_burst_phase=True,
        )
        if onpolicy_capsule_dir is not None:
            op_c_meta = validate_export_meta(
                onpolicy_capsule_dir,
                expected_set="capsule",
                expected_base=30000,
                expected_pimc="pimc none",
                expected_encoder=encoder,
                expected_model_sha=expected_model_sha,
                require_burst_phase=True,
            )
            if op_f_meta.get("model_sha") != op_c_meta.get("model_sha"):
                raise ValueError(
                    f"onpolicy field model_sha {op_f_meta.get('model_sha')!r} != "
                    f"capsule model_sha {op_c_meta.get('model_sha')!r}"
                )
        if a23_field_dir is not None:
            base_enc = "computed_pt" if extra_a23_field_dir is not None else encoder
            fm = validate_export_meta(
                a23_field_dir,
                expected_set="field",
                expected_base=20000,
                expected_pimc="pimc 16/160/10",
                expected_encoder=base_enc,
            )
            if extra_a23_field_dir is not None:
                validate_extra_sidecar_meta(fm, extra_a23_field_dir)
        if a23_capsule_dir is not None:
            base_enc = "computed_pt" if extra_a23_capsule_dir is not None else encoder
            cm = validate_export_meta(
                a23_capsule_dir,
                expected_set="capsule",
                expected_base=21000,
                expected_pimc="pimc 16/160/10",
                expected_encoder=base_enc,
            )
            if extra_a23_capsule_dir is not None:
                validate_extra_sidecar_meta(cm, extra_a23_capsule_dir)

    xs_tr: list[np.ndarray] = []
    ys_tr: list[np.ndarray] = []
    xs_va: list[np.ndarray] = []
    ys_va: list[np.ndarray] = []
    extra_evals: dict[str, tuple[np.ndarray, np.ndarray]] = {}
    info: dict = {
        "target": "winner" if vsearch_alpha == 0.0 else f"winner_blend_vsearch_{vsearch_alpha:.3f}",
        "vsearch_alpha": vsearch_alpha,
        "encoder": encoder,
        "sources": {},
    }

    # On-policy field (base 29000)
    opf = ExportedSplit(onpolicy_field_dir, dim=dim)
    opf_tr_ids = _game_ids_in_reps(opf.games, onpolicy_field_train_reps, "onpolicy_field_train")
    opf_va_ids = _game_ids_in_reps(opf.games, onpolicy_field_val_reps, "onpolicy_field_val")
    if len(opf_va_ids) == 0:
        raise ValueError("onpolicy_field_val_reps must select at least one validation game")
    x_opf_tr, y_opf_tr = opf.rows_for_games(
        opf_tr_ids, target="winner", exclude_burst_phases=(1,), vsearch_alpha=vsearch_alpha
    )
    x_opf_va, y_opf_va = opf.rows_for_games(opf_va_ids, target="winner", exclude_burst_phases=(1,))
    if len(y_opf_tr) > 0:
        xs_tr.append(x_opf_tr)
        ys_tr.append(y_opf_tr)
    xs_va.append(x_opf_va)
    ys_va.append(y_opf_va)
    extra_evals["val_onpolicy_field"] = (x_opf_va, y_opf_va)
    p2_xs, p2_ys = [], []
    x_opf_p2, y_opf_p2 = opf.rows_for_games(opf_va_ids, target="winner", only_burst_phases=(2,))
    if len(y_opf_p2) > 0:
        extra_evals["val_onpolicy_field_phase2"] = (x_opf_p2, y_opf_p2)
        p2_xs.append(x_opf_p2)
        p2_ys.append(y_opf_p2)
    for ph_name, ph_code in (("pure", 0), ("postburst", 3), ("preburst", 4)):
        x_ph, y_ph = opf.rows_for_games(opf_va_ids, target="winner", only_burst_phases=(ph_code,))
        if len(y_ph) > 0:
            extra_evals[f"val_onpolicy_field_{ph_name}"] = (x_ph, y_ph)
    info["sources"]["onpolicy_field"] = {
        "train_games": len(opf_tr_ids),
        "train_rows": len(y_opf_tr),
        "train_endings": opf.count_endings(opf_tr_ids),
        "train_phase_rows_all": opf.count_phase_rows(opf_tr_ids),
        "val_games": len(opf_va_ids),
        "val_rows": len(y_opf_va),
        "val_endings": opf.count_endings(opf_va_ids),
        "val_phase_rows_all": opf.count_phase_rows(opf_va_ids),
    }

    # On-policy capsule (base 30000)
    if onpolicy_capsule_dir is not None:
        opc = ExportedSplit(onpolicy_capsule_dir, dim=dim)
        opc_tr_ids = _game_ids_in_reps(opc.games, onpolicy_capsule_train_reps, "onpolicy_capsule_train")
        opc_va_ids = _game_ids_in_reps(opc.games, onpolicy_capsule_val_reps, "onpolicy_capsule_val")
        x_opc_tr, y_opc_tr = opc.rows_for_games(
            opc_tr_ids, target="winner", exclude_burst_phases=(1,), vsearch_alpha=vsearch_alpha
        )
        x_opc_va, y_opc_va = opc.rows_for_games(opc_va_ids, target="winner", exclude_burst_phases=(1,))
        if len(y_opc_tr) > 0:
            xs_tr.append(x_opc_tr)
            ys_tr.append(y_opc_tr)
        if len(y_opc_va) > 0:
            xs_va.append(x_opc_va)
            ys_va.append(y_opc_va)
            extra_evals["val_onpolicy_capsule"] = (x_opc_va, y_opc_va)
            x_opc_p2, y_opc_p2 = opc.rows_for_games(opc_va_ids, target="winner", only_burst_phases=(2,))
            if len(y_opc_p2) > 0:
                extra_evals["val_onpolicy_capsule_phase2"] = (x_opc_p2, y_opc_p2)
                p2_xs.append(x_opc_p2)
                p2_ys.append(y_opc_p2)
        info["sources"]["onpolicy_capsule"] = {
            "train_games": len(opc_tr_ids),
            "train_rows": len(y_opc_tr),
            "train_endings": opc.count_endings(opc_tr_ids),
            "train_phase_rows_all": opc.count_phase_rows(opc_tr_ids),
            "val_games": len(opc_va_ids),
            "val_rows": len(y_opc_va),
            "val_endings": opc.count_endings(opc_va_ids),
            "val_phase_rows_all": opc.count_phase_rows(opc_va_ids),
        }

    if p2_xs:
        extra_evals["val_onpolicy_phase2"] = (np.concatenate(p2_xs, axis=0), np.concatenate(p2_ys, axis=0))

    # A2.3 true-state field (base 20000)
    a23_va_xs, a23_va_ys = [], []
    if a23_field_dir is not None:
        af = ExportedSplit(a23_field_dir, dim=dim, extra_dir=extra_a23_field_dir)
        af_tr_ids = _game_ids_in_reps(af.games, a23_field_train_reps, "a23_field_train")
        af_va_ids = _game_ids_in_reps(af.games, a23_field_val_reps, "a23_field_val")
        x_af_tr, y_af_tr = af.rows_for_games(af_tr_ids, target="winner")
        x_af_va, y_af_va = af.rows_for_games(af_va_ids, target="winner")
        if len(y_af_tr) > 0:
            xs_tr.append(x_af_tr)
            ys_tr.append(y_af_tr)
        if len(y_af_va) > 0:
            extra_evals["val_a23_field"] = (x_af_va, y_af_va)
            a23_va_xs.append(x_af_va)
            a23_va_ys.append(y_af_va)
        info["sources"]["a23_field"] = {
            "train_games": len(af_tr_ids),
            "train_rows": len(y_af_tr),
            "train_endings": af.count_endings(af_tr_ids),
            "val_games": len(af_va_ids),
            "val_rows": len(y_af_va),
            "val_endings": af.count_endings(af_va_ids),
        }

    # A2.3 true-state capsule (base 21000)
    if a23_capsule_dir is not None:
        ac = ExportedSplit(a23_capsule_dir, dim=dim, extra_dir=extra_a23_capsule_dir)
        ac_tr_ids = _game_ids_in_reps(ac.games, a23_capsule_train_reps, "a23_capsule_train")
        ac_va_ids = _game_ids_in_reps(ac.games, a23_capsule_val_reps, "a23_capsule_val")
        x_ac_tr, y_ac_tr = ac.rows_for_games(ac_tr_ids, target="winner")
        x_ac_va, y_ac_va = ac.rows_for_games(ac_va_ids, target="winner")
        if len(y_ac_tr) > 0:
            xs_tr.append(x_ac_tr)
            ys_tr.append(y_ac_tr)
        if len(y_ac_va) > 0:
            extra_evals["val_a23_capsule"] = (x_ac_va, y_ac_va)
            a23_va_xs.append(x_ac_va)
            a23_va_ys.append(y_ac_va)
        info["sources"]["a23_capsule"] = {
            "train_games": len(ac_tr_ids),
            "train_rows": len(y_ac_tr),
            "train_endings": ac.count_endings(ac_tr_ids),
            "val_games": len(ac_va_ids),
            "val_rows": len(y_ac_va),
            "val_endings": ac.count_endings(ac_va_ids),
        }

    if a23_va_xs:
        extra_evals["val_a23_combined"] = (np.concatenate(a23_va_xs, axis=0), np.concatenate(a23_va_ys, axis=0))

    if not xs_tr:
        raise ValueError("mixed training selection produced zero training rows")
    x_train = np.concatenate(xs_tr, axis=0)
    y_train = np.concatenate(ys_tr, axis=0)
    x_val = np.concatenate(xs_va, axis=0)
    y_val = np.concatenate(ys_va, axis=0)
    info["n_train_rows"] = len(y_train)
    info["n_val_onpolicy_rows"] = len(y_val)
    return x_train, y_train, x_val, y_val, extra_evals, info


def _canonical_active_game_ids(games: list[dict], max_rep: int) -> np.ndarray:
    """Return active `game_idx` values ordered canonically by `(pair_or_deck, rep)`
    so `SUBSET_ORDER_SEED` permutations are invariant to `EX_IN_DIR` shard ordering."""
    active = [g for g in games if g["rep"] <= max_rep]
    active.sort(key=lambda g: (g["pair_or_deck"], g["rep"]))
    keys = [(g["pair_or_deck"], g["rep"]) for g in active]
    if len(keys) != len(set(keys)):
        raise ValueError("duplicate (pair_or_deck, rep) in active games")
    return np.array([g["game_idx"] for g in active], dtype=np.uint32)


def select_train_and_val(
    field_dir: Path,
    capsule_dir: Path | None,
    n_field_games: int,
    field_active_max_rep: int = FIELD_ACTIVE_MAX_REP,
    capsule_active_max_rep: int = CAPSULE_ACTIVE_MAX_REP,
    verify_meta: bool = True,
    target: str = "y16",
    expected_encoder: str | None = None,
    extra_field_dir: Path | None = None,
    extra_capsule_dir: Path | None = None,
) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, dict]:
    """Build nested training subset + fixed internal validation split by game."""
    enc = expected_encoder or "printed_pt"
    dim = ENCODER_DIMS[enc]
    if extra_field_dir is not None or extra_capsule_dir is not None:
        if enc != "basic_e3":
            raise ValueError("--extra-*-dir is valid only with --encoder basic_e3")
        if extra_field_dir is None or (capsule_dir is not None and extra_capsule_dir is None):
            raise ValueError("sidecar basic_e3 mode requires --extra-field-dir (and --extra-capsule-dir when --capsule-dir is set)")
    base_enc_for_meta = "computed_pt" if extra_field_dir is not None else expected_encoder
    if verify_meta:
        fm = validate_export_meta(
            field_dir, expected_set="field", expected_base=20000, expected_encoder=base_enc_for_meta
        )
        if extra_field_dir is not None:
            validate_extra_sidecar_meta(fm, extra_field_dir)
        if capsule_dir is not None:
            cm = validate_export_meta(
                capsule_dir, expected_set="capsule", expected_base=21000, expected_encoder=base_enc_for_meta
            )
            if extra_capsule_dir is not None:
                validate_extra_sidecar_meta(cm, extra_capsule_dir)

    rng = np.random.default_rng(SUBSET_ORDER_SEED)

    field = ExportedSplit(field_dir, dim=dim, extra_dir=extra_field_dir)
    f_active = _canonical_active_game_ids(field.games, field_active_max_rep)
    f_val = np.array([g["game_idx"] for g in field.games if g["rep"] > field_active_max_rep], dtype=np.uint32)
    if len(f_val) == 0:
        raise ValueError(f"no internal validation games found in {field_dir} with rep > {field_active_max_rep}")
    if n_field_games > len(f_active):
        raise ValueError(f"requested {n_field_games} field games, only {len(f_active)} active available")
    f_order = rng.permutation(f_active)
    f_train_ids = f_order[:n_field_games]

    x_ft, y_ft = field.rows_for_games(f_train_ids, target=target)
    x_fv, y_fv = field.rows_for_games(f_val, target=target)
    xs_tr = [x_ft]
    ys_tr = [y_ft]
    xs_va = [x_fv]
    ys_va = [y_fv]
    n_cap_train = 0
    n_cap_val = 0
    n_non_win_train = field.count_non_win_games(f_train_ids)
    n_non_win_val = field.count_non_win_games(f_val)

    if capsule_dir is not None:
        cap = ExportedSplit(capsule_dir, dim=dim, extra_dir=extra_capsule_dir)
        c_active = _canonical_active_game_ids(cap.games, capsule_active_max_rep)
        c_val = np.array([g["game_idx"] for g in cap.games if g["rep"] > capsule_active_max_rep], dtype=np.uint32)
        n_cap_train = min(len(c_active), round(n_field_games * len(c_active) / max(1, len(f_active))))
        c_order = rng.permutation(c_active)
        c_train_ids = c_order[:n_cap_train]
        x_ct, y_ct = cap.rows_for_games(c_train_ids, target=target)
        xs_tr.append(x_ct)
        ys_tr.append(y_ct)
        n_non_win_train += cap.count_non_win_games(c_train_ids)
        if len(c_val) > 0:
            x_cv, y_cv = cap.rows_for_games(c_val, target=target)
            xs_va.append(x_cv)
            ys_va.append(y_cv)
            n_cap_val = len(c_val)
            n_non_win_val += cap.count_non_win_games(c_val)

    x_train = np.concatenate(xs_tr, axis=0)
    y_train = np.concatenate(ys_tr, axis=0)
    x_val = np.concatenate(xs_va, axis=0)
    y_val = np.concatenate(ys_va, axis=0)
    info = {
        "target": target,
        "encoder": expected_encoder or "printed_pt",
        "n_field_train_games": len(f_train_ids),
        "n_field_val_games": len(f_val),
        "n_capsule_train_games": int(n_cap_train),
        "n_capsule_val_games": int(n_cap_val),
        "n_non_win_train_games": int(n_non_win_train),
        "n_non_win_val_games": int(n_non_win_val),
        "n_train_rows": len(y_train),
        "n_val_rows": len(y_val),
    }
    return x_train, y_train, x_val, y_val, info


# ---------------------------------------------------------------------------
# Standardization & Training
# ---------------------------------------------------------------------------

def fit_standardizer(x_train: np.ndarray, std_floor: float = STD_FLOOR) -> tuple[np.ndarray, np.ndarray]:
    """Compute column mean & std (clamped >= std_floor) on the active training set ONLY.
    Because every BasicE2Encoder feature lies in [-1, 1], std_floor=0.05 prevents a
    rare/constant-in-train feature from blowing up at inference or rollout leaves."""
    means = x_train.mean(axis=0, dtype=np.float64).astype(np.float32)
    stds = np.maximum(x_train.std(axis=0, dtype=np.float64), std_floor).astype(np.float32)
    return means, stds


def label_self_entropy(y: np.ndarray) -> float:
    """Mean binary entropy H(y, y) in nats for soft labels y in [0, 1]."""
    y64 = np.asarray(y, dtype=np.float64)
    # 0 * log(0) = 0 cleanly via masking.
    h = np.zeros_like(y64)
    m = (y64 > 0.0) & (y64 < 1.0)
    ym = y64[m]
    h[m] = -(ym * np.log(ym) + (1.0 - ym) * np.log(1.0 - ym))
    return float(h.mean()) if len(h) > 0 else 0.0


def eval_metrics(
    model: nn.Module,
    x_raw: np.ndarray,
    y: np.ndarray,
    means: np.ndarray,
    stds: np.ndarray,
    batch_size: int = 8192,
    device: torch.device = torch.device("cpu"),
) -> dict[str, float]:
    """Return CE, label self-entropy H(y, y), excess CE (KL), and Brier on (x_raw, y)."""
    model.eval()
    loss_fn = nn.BCEWithLogitsLoss(reduction="sum")
    total_loss = 0.0
    total_brier = 0.0
    n = len(y)
    with torch.no_grad():
        for i in range(0, n, batch_size):
            xb = (x_raw[i:i + batch_size] - means) / stds
            xt = torch.from_numpy(xb).to(device)
            yt = torch.from_numpy(y[i:i + batch_size]).to(device)
            logits = model(xt)
            total_loss += float(loss_fn(logits, yt).item())
            probs = torch.sigmoid(logits)
            total_brier += float(((probs - yt) ** 2).sum().item())
    ce = total_loss / max(1, n)
    h_self = label_self_entropy(y)
    return {
        "ce": ce,
        "self_entropy": h_self,
        "excess_ce": ce - h_self,
        "brier": total_brier / max(1, n),
        "n_rows": int(n),
    }


def eval_bce(
    model: nn.Module,
    x_raw: np.ndarray,
    y: np.ndarray,
    means: np.ndarray,
    stds: np.ndarray,
    batch_size: int = 8192,
    device: torch.device = torch.device("cpu"),
) -> float:
    return eval_metrics(model, x_raw, y, means, stds, batch_size=batch_size, device=device)["ce"]


def train_model(
    x_train: np.ndarray,
    y_train: np.ndarray,
    x_val: np.ndarray,
    y_val: np.ndarray,
    model_kind: str,
    hidden: int,
    seed: int,
    batch_size: int = 1024,
    lr: float = 1e-3,
    weight_decay: float = 1e-4,
    dropout: float = 0.0,
    patience: int = 5,
    min_delta: float = 1e-4,
    max_epochs: int = 50,
    min_steps: int = 500,
    device_str: str = "cpu",
) -> tuple[nn.Module, np.ndarray, np.ndarray, dict]:
    if not (0.0 <= dropout < 1.0):
        raise ValueError(f"dropout must be in [0, 1), got {dropout}")
    d = int(x_train.shape[1])
    torch.manual_seed(seed)
    np_rng = np.random.default_rng(seed)
    device = torch.device(device_str)
    if device.type == "cuda":
        torch.cuda.manual_seed_all(seed)

    means, stds = fit_standardizer(x_train)
    # Standardize training array once in float32.
    x_tr_std = ((x_train - means) / stds).astype(np.float32, copy=False)

    if model_kind == "linear":
        model: nn.Module = LinearLeaf(d).to(device)
    elif model_kind == "mlp":
        model = ReluMlpLeaf(d, hidden=hidden, dropout=dropout).to(device)
    else:
        raise ValueError(f"unknown model kind {model_kind}")

    opt = torch.optim.AdamW(model.parameters(), lr=lr, weight_decay=weight_decay)
    loss_fn = nn.BCEWithLogitsLoss()

    n = len(y_train)
    use_gpu_resident = device.type == "cuda"
    if use_gpu_resident:
        x_tr_gpu = torch.from_numpy(x_tr_std).to(device)
        y_tr_gpu = torch.from_numpy(y_train).to(device)
        x_va_gpu = torch.from_numpy(((x_val - means) / stds).astype(np.float32, copy=False)).to(device)
        y_va_gpu = torch.from_numpy(y_val).to(device)
        gpu_gen = torch.Generator(device=device)
        gpu_gen.manual_seed(seed * 1_000_003 + 17)
        val_loss_sum_fn = nn.BCEWithLogitsLoss(reduction="sum")
    else:
        x_tr_gpu = y_tr_gpu = x_va_gpu = y_va_gpu = gpu_gen = val_loss_sum_fn = None

    best_val = math.inf
    best_state = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}
    best_epoch = 0
    bad_epochs = 0
    total_steps = 0
    last_train_ce = math.nan

    for epoch in range(1, max_epochs + 1):
        model.train()
        epoch_loss_sum = 0.0
        if use_gpu_resident:
            assert x_tr_gpu is not None and y_tr_gpu is not None and gpu_gen is not None
            perm_g = torch.randperm(n, generator=gpu_gen, device=device)
            for i in range(0, n, batch_size):
                idx = perm_g[i:i + batch_size]
                xt = x_tr_gpu.index_select(0, idx)
                yt = y_tr_gpu.index_select(0, idx)
                opt.zero_grad(set_to_none=True)
                logits = model(xt)
                loss = loss_fn(logits, yt)
                loss.backward()
                opt.step()
                epoch_loss_sum += float(loss.item()) * int(idx.numel())
                total_steps += 1

            model.eval()
            assert x_va_gpu is not None and y_va_gpu is not None and val_loss_sum_fn is not None
            va_sum = 0.0
            n_va = int(y_va_gpu.numel())
            with torch.no_grad():
                for i in range(0, n_va, 8192):
                    va_sum += float(val_loss_sum_fn(model(x_va_gpu[i:i + 8192]), y_va_gpu[i:i + 8192]).item())
            val_ce = va_sum / max(1, n_va)
        else:
            perm = np_rng.permutation(n)
            for i in range(0, n, batch_size):
                idx = perm[i:i + batch_size]
                xt = torch.from_numpy(x_tr_std[idx]).to(device)
                yt = torch.from_numpy(y_train[idx]).to(device)
                opt.zero_grad(set_to_none=True)
                logits = model(xt)
                loss = loss_fn(logits, yt)
                loss.backward()
                opt.step()
                epoch_loss_sum += float(loss.item()) * len(idx)
                total_steps += 1
            val_ce = eval_bce(model, x_val, y_val, means, stds, device=device)

        last_train_ce = epoch_loss_sum / max(1, n)

        if val_ce < best_val - min_delta:
            best_val = val_ce
            best_state = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}
            best_epoch = epoch
            bad_epochs = 0
        else:
            if val_ce < best_val:
                best_val = val_ce
                best_state = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}
                best_epoch = epoch
            if total_steps >= min_steps:
                bad_epochs += 1

        if total_steps >= min_steps and bad_epochs >= patience:
            break

    model.cpu()
    model.load_state_dict(best_state)
    model.eval()
    if use_gpu_resident:
        del x_tr_gpu, y_tr_gpu, x_va_gpu, y_va_gpu
        torch.cuda.empty_cache()
    metrics = {
        "model": model_kind,
        "dim": d,
        "hidden": hidden if model_kind == "mlp" else 0,
        "dropout": dropout if model_kind == "mlp" else 0.0,
        "seed": seed,
        "best_epoch": best_epoch,
        "epochs_run": epoch,
        "total_steps": total_steps,
        "last_train_ce": last_train_ce,
        "best_val_ce": best_val,
        "n_params": sum(p.numel() for p in model.parameters()),
    }
    return model, means, stds, metrics


def export_model(
    model: nn.Module,
    means: np.ndarray,
    stds: np.ndarray,
    out_path: Path,
    encoder: str = "printed_pt",
    awgt_version: int = AWGT_VERSION_V2,
) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    d = ENCODER_DIMS[encoder]
    if isinstance(model, LinearLeaf):
        w = model.fc.weight.detach().cpu().numpy().reshape(d)
        b = float(model.fc.bias.detach().cpu().item())
        save_awgt_linear(out_path, means, stds, w, b, encoder=encoder, awgt_version=awgt_version)
    elif isinstance(model, ReluMlpLeaf):
        w1 = model.fc1.weight.detach().cpu().numpy()  # (H, d) row-major
        b1 = model.fc1.bias.detach().cpu().numpy()
        w2 = model.fc2.weight.detach().cpu().numpy().reshape(-1)
        b2 = float(model.fc2.bias.detach().cpu().item())
        save_awgt_mlp(
            out_path, means, stds, w1, b1, w2, b2,
            activation=ACT_RELU, encoder=encoder, awgt_version=awgt_version,
        )
    else:
        raise TypeError(f"unsupported model {type(model)}")


# ---------------------------------------------------------------------------
# Subcommands
# ---------------------------------------------------------------------------

def cmd_parity_fixture(out_dir: Path, hidden: int, n_inputs: int, seed: int) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)

    means = rng.normal(0.0, 0.5, size=(DIM,)).astype(np.float32)
    stds = rng.uniform(0.2, 2.0, size=(DIM,)).astype(np.float32)
    inputs = rng.normal(0.0, 1.0, size=(n_inputs, DIM)).astype(np.float32)

    mlp = ReluMlpLeaf(DIM, hidden=hidden).eval()
    lin = LinearLeaf(DIM).eval()

    export_model(mlp, means, stds, out_dir / "mlp.awgt", encoder="printed_pt", awgt_version=AWGT_VERSION)
    export_model(lin, means, stds, out_dir / "linear.awgt", encoder="printed_pt", awgt_version=AWGT_VERSION)
    export_model(mlp, means, stds, out_dir / "mlp_v2_computed.awgt", encoder="computed_pt", awgt_version=AWGT_VERSION_V2)
    export_model(lin, means, stds, out_dir / "linear_v2_computed.awgt", encoder="computed_pt", awgt_version=AWGT_VERSION_V2)

    x_std = torch.from_numpy(((inputs - means) / stds).astype(np.float32))
    with torch.no_grad():
        exp_mlp = torch.sigmoid(mlp(x_std)).numpy().astype("<f4")
        exp_lin = torch.sigmoid(lin(x_std)).numpy().astype("<f4")

    inputs.astype("<f4").tofile(out_dir / "inputs.f32")
    exp_mlp.tofile(out_dir / "expected_mlp.f32")
    exp_lin.tofile(out_dir / "expected_linear.f32")

    # A2.5 BasicE3 parity fixture (dim=167, encoder_code=3, trained with dropout=0.2 in eval mode).
    means_e3 = rng.normal(0.0, 0.5, size=(DIM_E3,)).astype(np.float32)
    stds_e3 = rng.uniform(0.2, 2.0, size=(DIM_E3,)).astype(np.float32)
    inputs_e3 = rng.normal(0.0, 1.0, size=(n_inputs, DIM_E3)).astype(np.float32)
    mlp_e3 = ReluMlpLeaf(DIM_E3, hidden=hidden, dropout=0.2).eval()
    lin_e3 = LinearLeaf(DIM_E3).eval()
    export_model(mlp_e3, means_e3, stds_e3, out_dir / "mlp_v2_basic_e3.awgt", encoder="basic_e3", awgt_version=AWGT_VERSION_V2)
    export_model(lin_e3, means_e3, stds_e3, out_dir / "linear_v2_basic_e3.awgt", encoder="basic_e3", awgt_version=AWGT_VERSION_V2)
    x_std_e3 = torch.from_numpy(((inputs_e3 - means_e3) / stds_e3).astype(np.float32))
    with torch.no_grad():
        exp_mlp_e3 = torch.sigmoid(mlp_e3(x_std_e3)).numpy().astype("<f4")
        exp_lin_e3 = torch.sigmoid(lin_e3(x_std_e3)).numpy().astype("<f4")
    inputs_e3.astype("<f4").tofile(out_dir / "inputs_e3.f32")
    exp_mlp_e3.tofile(out_dir / "expected_mlp_e3.f32")
    exp_lin_e3.tofile(out_dir / "expected_linear_e3.f32")

    print(f"wrote parity fixture to {out_dir} (n={n_inputs}, hidden={hidden}, e2+e3)")


def cmd_smoke() -> None:
    rng = np.random.default_rng(7)
    n_tr, n_va = 6000, 1500
    x_tr = rng.normal(0.0, 1.0, size=(n_tr, DIM)).astype(np.float32)
    x_va = rng.normal(0.0, 1.0, size=(n_va, DIM)).astype(np.float32)
    # Nonlinear soft target: depends on x[:, 0] * x[:, 1] + 0.5 * x[:, 2]
    logit_tr = 1.5 * x_tr[:, 0] * x_tr[:, 1] + 0.8 * x_tr[:, 2]
    logit_va = 1.5 * x_va[:, 0] * x_va[:, 1] + 0.8 * x_va[:, 2]
    y_tr = (1.0 / (1.0 + np.exp(-logit_tr))).astype(np.float32)
    y_va = (1.0 / (1.0 + np.exp(-logit_va))).astype(np.float32)
    # Constant-in-train feature spike check (Blocker 1 regression): column 10 is
    # identically 0.0 in training, then jumps to 0.2 on a held-out row (e.g. a
    # poison/energy counter). With STD_FLOOR=0.05, standardized value is 4.0
    # rather than 200,000, so neither model saturates to 0/1 or blows up CE.
    x_tr[:, 10] = 0.0
    x_va[:, 10] = 0.0
    # Trivial constant-0.5 BCE is ln(2) ≈ 0.6931; use batch_size=256 on this
    # tiny 6,000-row synthetic set so AdamW(lr=1e-3) takes ~1,000 steps.
    lin_m, lin_means, lin_stds, lin_met = train_model(
        x_tr, y_tr, x_va, y_va, "linear", 0, seed=1, batch_size=256, max_epochs=50, min_steps=300
    )
    mlp_m, mlp_means, mlp_stds, mlp_met = train_model(
        x_tr, y_tr, x_va, y_va, "mlp", 128, seed=1, batch_size=256, max_epochs=50, min_steps=300
    )
    assert lin_stds[10] == np.float32(STD_FLOOR) and mlp_stds[10] == np.float32(STD_FLOOR)
    assert lin_met["best_val_ce"] < 0.66, f"linear failed to learn: {lin_met}"
    assert mlp_met["best_val_ce"] < lin_met["best_val_ce"] - 0.05, (
        f"MLP should beat linear on quadratic target: mlp={mlp_met['best_val_ce']} vs lin={lin_met['best_val_ce']}"
    )
    # Inject a rare feature value on one validation row and verify CE stays well-behaved.
    x_spike = x_va.copy()
    x_spike[0, 10] = 0.2
    ce_lin_spike = eval_bce(lin_m, x_spike, y_va, lin_means, lin_stds)
    ce_mlp_spike = eval_bce(mlp_m, x_spike, y_va, mlp_means, mlp_stds)
    assert abs(ce_lin_spike - lin_met["best_val_ce"]) < 0.005, (
        f"linear CE jumped on rare feature: {ce_lin_spike} vs {lin_met['best_val_ce']}"
    )
    assert abs(ce_mlp_spike - mlp_met["best_val_ce"]) < 0.005, (
        f"MLP CE jumped on rare feature: {ce_mlp_spike} vs {mlp_met['best_val_ce']}"
    )
    # Check that row 0 did not saturate to exact 0 or 1.
    with torch.no_grad():
        p_mlp = float(torch.sigmoid(mlp_m(torch.from_numpy((x_spike[:1] - mlp_means) / mlp_stds))).item())
        p_lin = float(torch.sigmoid(lin_m(torch.from_numpy((x_spike[:1] - lin_means) / lin_stds))).item())
    assert 1e-4 < p_mlp < 1.0 - 1e-4 and 1e-4 < p_lin < 1.0 - 1e-4, f"saturated: mlp={p_mlp}, lin={p_lin}"
    with tempfile.TemporaryDirectory() as td:
        p = Path(td)
        export_model(lin_m, lin_means, lin_stds, p / "lin_v1.awgt", encoder="printed_pt", awgt_version=AWGT_VERSION)
        export_model(mlp_m, mlp_means, mlp_stds, p / "mlp_v1.awgt", encoder="printed_pt", awgt_version=AWGT_VERSION)
        export_model(lin_m, lin_means, lin_stds, p / "lin.awgt", encoder="computed_pt", awgt_version=AWGT_VERSION_V2)
        export_model(mlp_m, mlp_means, mlp_stds, p / "mlp.awgt", encoder="computed_pt", awgt_version=AWGT_VERSION_V2)
        assert (p / "mlp_v1.awgt").stat().st_size == 24 + 4 * (2 * DIM + 128 * DIM + 256 + 1)
        assert (p / "lin_v1.awgt").stat().st_size == 24 + 4 * (3 * DIM + 1)
        assert (p / "mlp.awgt").stat().st_size == 28 + 4 * (2 * DIM + 128 * DIM + 256 + 1)
        assert (p / "lin.awgt").stat().st_size == 28 + 4 * (3 * DIM + 1)

        # Exercise label-free feature-stats without any y.f32 file present,
        # including capsule pooling (column 10 is constant 0 in field, varies in
        # capsule -> pooled std > 0.05 so NOT floored; column 11 is constant 0 in
        # both -> IS floored), meta.json base guards, and EX_IN_DIR order invariance.
        def write_meta(d: Path, set_name: str, base: int, games: int, rows: int) -> None:
            (d / "meta.json").write_text(
                json.dumps({
                    "set": set_name,
                    "base": base,
                    "pimc": "pimc 16/160/10",
                    "lab_stride": 4,
                    "both_perspectives": True,
                    "games": games,
                    "rows": rows,
                }),
                encoding="utf-8",
            )

        fs_field = p / "fs_field"
        fs_cap = p / "fs_cap"
        fs_heldout_cap = p / "fs_heldout_cap"
        fs_field.mkdir()
        fs_cap.mkdir()
        fs_heldout_cap.mkdir()
        x_f = x_tr.copy()
        x_f[:, 10] = 0.0
        x_f[:, 11] = 0.0
        x_f.astype("<f4").tofile(fs_field / "X.f32")
        np.zeros(len(x_f), dtype="<u4").tofile(fs_field / "game_idx.u32")
        (fs_field / "games.tsv").write_text(
            f"game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows\n"
            f"0\tfield:0:0\tfield\t0\t0\t0\t1\twin\t0\t{len(x_f)}\n",
            encoding="utf-8",
        )
        write_meta(fs_field, "field", 20000, 1, len(x_f))
        x_c = rng.normal(0.0, 1.0, size=(600, DIM)).astype(np.float32)
        x_c[:, 10] = rng.uniform(-1.0, 1.0, size=(600,)).astype(np.float32)
        x_c[:, 11] = 0.0
        x_c.astype("<f4").tofile(fs_cap / "X.f32")
        np.zeros(len(x_c), dtype="<u4").tofile(fs_cap / "game_idx.u32")
        (fs_cap / "games.tsv").write_text(
            f"game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows\n"
            f"0\tcapsule:0:0\tcapsule\t0\t0\t0\t0\twin\t0\t{len(x_c)}\n",
            encoding="utf-8",
        )
        write_meta(fs_cap, "capsule", 21000, 1, len(x_c))
        # Held-out capsule export (base 23000, reps 0..199) passed as --capsule-dir MUST FAIL.
        write_meta(fs_heldout_cap, "capsule", 23000, 1, len(x_c))
        try:
            compute_feature_stats(fs_field, capsule_dir=fs_heldout_cap, field_max_rep=29, subset_sizes=[1])
            raise AssertionError("expected base-23000 capsule rejection")
        except ValueError as e:
            assert "base=23000 != expected 21000" in str(e), f"unexpected err: {e}"

        fs_field_only = compute_feature_stats(fs_field, capsule_dir=None, field_max_rep=29, subset_sizes=[1])
        assert {c["col"] for c in fs_field_only["subsets"][0]["below_floor_cols"]} == {10, 11}
        fs_pooled = compute_feature_stats(fs_field, capsule_dir=fs_cap, field_max_rep=29, capsule_max_rep=937, subset_sizes=[1])
        assert {c["col"] for c in fs_pooled["subsets"][0]["below_floor_cols"]} == {11}
        assert fs_pooled["subsets"][0]["n_rows"] == len(x_f) + len(x_c)

        # Canonical (pair_or_deck, rep) ordering regression: two exports with reversed
        # games.tsv / shard order must select the exact same subset rows.
        ord_a = p / "ord_a"
        ord_b = p / "ord_b"
        ord_a.mkdir()
        ord_b.mkdir()
        # 5 active games (reps 0..4) + 1 val game (rep 30), 2 rows each, distinct features.
        game_specs = [(pair, rep) for pair, rep in [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (0, 30)]]
        rows_by_key = {
            spec: (
                np.full((2, DIM), float(spec[0] * 100 + spec[1]), dtype=np.float32),
                np.full((2,), 0.5, dtype=np.float32),
            )
            for spec in game_specs
        }
        for out_d, spec_order in [(ord_a, game_specs), (ord_b, list(reversed(game_specs)))]:
            xs = np.concatenate([rows_by_key[s][0] for s in spec_order], axis=0)
            ys = np.concatenate([rows_by_key[s][1] for s in spec_order], axis=0)
            gids = np.repeat(np.arange(len(spec_order), dtype="<u4"), 2)
            xs.astype("<f4").tofile(out_d / "X.f32")
            ys.astype("<f4").tofile(out_d / "y.f32")
            gids.tofile(out_d / "game_idx.u32")
            lines = ["game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows"]
            for gi, (pair, rep) in enumerate(spec_order):
                lines.append(f"{gi}\tfield:{pair}:{rep}\tfield\t{pair}\t{rep}\t0\t1\twin\t0\t2")
            (out_d / "games.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8")
            write_meta(out_d, "field", 20000, len(spec_order), len(ys))

        xa, ya, xva, yva, _ = select_train_and_val(ord_a, None, n_field_games=3)
        xb, yb, xvb, yvb, _ = select_train_and_val(ord_b, None, n_field_games=3)
        assert set(xa[:, 0].tolist()) == set(xb[:, 0].tolist()), (
            f"subset depended on games.tsv order: {xa[:, 0].tolist()} vs {xb[:, 0].tolist()}"
        )
        assert np.array_equal(xva, xvb) and np.array_equal(yva, yvb)
        fs_a = compute_feature_stats(ord_a, None, field_max_rep=29, subset_sizes=[3])
        fs_b = compute_feature_stats(ord_b, None, field_max_rep=29, subset_sizes=[3])
        assert fs_a["subsets"][0]["n_rows"] == fs_b["subsets"][0]["n_rows"]
        assert fs_a["subsets"][0]["below_floor_cols"] == fs_b["subsets"][0]["below_floor_cols"]

        # A2.4 guards: winner target construction (seat0 win, seat1 win, non-win -> 0.5)
        # and encoder provenance checks.
        win_d = p / "win_d"
        win_d.mkdir()
        wx = np.zeros((8, DIM), dtype=np.float32)
        wy = np.full((8,), 0.25, dtype=np.float32)
        wg = np.array([0, 0, 1, 1, 2, 2, 3, 3], dtype="<u4")
        wp = np.array([0, 1, 0, 1, 0, 1, 0, 1], dtype=np.uint8)
        wx.astype("<f4").tofile(win_d / "X.f32")
        wy.astype("<f4").tofile(win_d / "y.f32")
        wg.tofile(win_d / "game_idx.u32")
        wp.tofile(win_d / "perspective.u8")
        (win_d / "games.tsv").write_text(
            "game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows\n"
            "0\tfield:0:0\tfield\t0\t0\t0\t1\twin\t0\t2\n"
            "1\tfield:0:1\tfield\t0\t1\t0\t1\twin\t1\t2\n"
            "2\tfield:1:0\tfield\t1\t0\t0\t1\tdraw\t-\t2\n"
            "3\tfield:0:30\tfield\t0\t30\t0\t1\twall\t-\t2\n",
            encoding="utf-8",
        )
        # Legacy meta (no `encoder` field) accepted for printed_pt, rejected for computed_pt.
        write_meta(win_d, "field", 20000, 4, 8)
        validate_export_meta(win_d, "field", 20000, expected_encoder="printed_pt")
        try:
            validate_export_meta(win_d, "field", 20000, expected_encoder="computed_pt")
            raise AssertionError("expected legacy meta rejection for computed_pt")
        except ValueError as e:
            assert "encoder=None" in str(e), f"unexpected err: {e}"
        # Explicit computed_pt meta accepted for computed_pt, rejected for printed_pt.
        meta_c = json.loads((win_d / "meta.json").read_text(encoding="utf-8"))
        meta_c["encoder"] = "basic_e2_computed_pt"
        (win_d / "meta.json").write_text(json.dumps(meta_c), encoding="utf-8")
        validate_export_meta(win_d, "field", 20000, expected_encoder="computed_pt")
        try:
            validate_export_meta(win_d, "field", 20000, expected_encoder="printed_pt")
            raise AssertionError("expected computed_pt rejection for printed_pt")
        except ValueError as e:
            assert "basic_e2_computed_pt" in str(e), f"unexpected err: {e}"

        _, ytr_w, _, yva_w, winfo = select_train_and_val(
            win_d, None, n_field_games=3, target="winner", expected_encoder="computed_pt"
        )
        # 3 active games: g0 (p0 wins -> [1,0]), g1 (p1 wins -> [0,1]), g2 (draw -> [0.5,0.5]).
        assert np.array_equal(ytr_w, np.array([1.0, 0.0, 0.0, 1.0, 0.5, 0.5], dtype=np.float32)), ytr_w
        assert np.array_equal(yva_w, np.array([0.5, 0.5], dtype=np.float32)), yva_w
        assert winfo["n_non_win_train_games"] == 1 and winfo["n_non_win_val_games"] == 1

        # Registered export-diff gate: printed vs computed must match byte-for-byte
        # outside X columns {27, 28, 77, 78} and fail loudly if any other column differs.
        diff_p = p / "diff_p"
        diff_c = p / "diff_c"
        diff_p.mkdir()
        diff_c.mkdir()
        for out_d, enc_tag, tweak_col in [
            (diff_p, "basic_e2_printed_pt", None),
            (diff_c, "basic_e2_computed_pt", 27),
        ]:
            xx = np.zeros((8, DIM), dtype=np.float32)
            if tweak_col is not None:
                xx[0, 27] = 0.5
                xx[1, 77] = 0.5
            xx.astype("<f4").tofile(out_d / "X.f32")
            wy.astype("<f4").tofile(out_d / "y.f32")
            wg.tofile(out_d / "game_idx.u32")
            np.ones(8, dtype=np.uint8).tofile(out_d / "is_mover.u8")
            wp.tofile(out_d / "perspective.u8")
            (out_d / "games.tsv").write_text((win_d / "games.tsv").read_text(encoding="utf-8"), encoding="utf-8")
            (out_d / "meta.json").write_text(
                json.dumps({
                    "set": "field",
                    "base": 20000,
                    "pimc": "pimc 16/160/10",
                    "encoder": enc_tag,
                    "lab_stride": 4,
                    "both_perspectives": True,
                    "games": 4,
                    "rows": 8,
                }),
                encoding="utf-8",
            )
        dr = verify_computed_pt_export_diff(diff_p, diff_c, expected_set="field", expected_base=20000)
        assert dr["rows_changed_pt_cols"] == 2 and dr["other_cols_bit_identical"] is True
        # Mutate a non-PT column (col 26) -> must raise ValueError.
        bad_x = np.fromfile(diff_c / "X.f32", dtype="<f4").reshape(8, DIM).copy()
        bad_x[3, 26] = 0.125
        bad_x.astype("<f4").tofile(diff_c / "X.f32")
        try:
            verify_computed_pt_export_diff(diff_p, diff_c, expected_set="field", expected_base=20000)
            raise AssertionError("expected diff-exports rejection on col 26 difference")
        except ValueError as e:
            assert "col 26" in str(e), f"unexpected err: {e}"

        # A2.5 guards: BasicE3 (`dim = 167`, `AWGT` v2 code `3`), `dropout = 0.2`,
        # and sidecar `X_extra.f32` assembly + metadata mismatch rejection.
        e3_tr = np.concatenate([x_tr, rng.normal(0.0, 1.0, size=(n_tr, DIM_E3_EXTRA)).astype(np.float32)], axis=1)
        e3_va = np.concatenate([x_va, rng.normal(0.0, 1.0, size=(n_va, DIM_E3_EXTRA)).astype(np.float32)], axis=1)
        e3_m, e3_means, e3_stds, e3_met = train_model(
            e3_tr, y_tr, e3_va, y_va, "mlp", 256, seed=1, batch_size=256, dropout=0.2, max_epochs=5, min_steps=100
        )
        assert e3_met["dim"] == DIM_E3 and e3_met["dropout"] == 0.2
        export_model(e3_m, e3_means, e3_stds, p / "mlp_e3.awgt", encoder="basic_e3", awgt_version=AWGT_VERSION_V2)
        assert (p / "mlp_e3.awgt").stat().st_size == 28 + 4 * (2 * DIM_E3 + 256 * DIM_E3 + 512 + 1)

        # Sidecar assembly: win_d (computed_pt, 8 rows) + extra_d (44 extras) -> (N, 167).
        extra_d = p / "extra_d"
        extra_d.mkdir()
        ex_arr = np.arange(8 * DIM_E3_EXTRA, dtype=np.float32).reshape(8, DIM_E3_EXTRA)
        ex_arr.astype("<f4").tofile(extra_d / "X_extra.f32")
        (extra_d / "probe_meta.json").write_text(
            json.dumps({
                "set": "field",
                "base": 20000,
                "pimc": "pimc 16/160/10",
                "lab_stride": 4,
                "both_perspectives": True,
                "extra_dim": DIM_E3_EXTRA,
                "games": 4,
                "rows": 8,
            }),
            encoding="utf-8",
        )
        xe3_tr, _, xe3_va, _, _ = select_train_and_val(
            win_d, None, n_field_games=3, target="winner", expected_encoder="basic_e3", extra_field_dir=extra_d
        )
        assert xe3_tr.shape == (6, DIM_E3) and xe3_va.shape == (2, DIM_E3)
        assert np.array_equal(xe3_va[:, DIM:], ex_arr[6:8])
        # Corrupt probe_meta base -> must fail loudly.
        (extra_d / "probe_meta.json").write_text(
            (extra_d / "probe_meta.json").read_text(encoding="utf-8").replace("20000", "22000"),
            encoding="utf-8",
        )
        try:
            select_train_and_val(
                win_d, None, n_field_games=3, target="winner", expected_encoder="basic_e3", extra_field_dir=extra_d
            )
            raise AssertionError("expected probe_meta base mismatch rejection")
        except ValueError as e:
            assert "base=22000" in str(e), f"unexpected err: {e}"

        # Restore valid probe_meta and test verify_e3_export_alignment (both full and prefix_only).
        (extra_d / "probe_meta.json").write_text(
            (extra_d / "probe_meta.json").read_text(encoding="utf-8").replace("22000", "20000"),
            encoding="utf-8",
        )
        native_e3 = p / "native_e3"
        native_e3.mkdir()
        np.concatenate([wx, ex_arr], axis=1).astype("<f4").tofile(native_e3 / "X.f32")
        for fn in ("y.f32", "game_idx.u32", "perspective.u8", "games.tsv"):
            (native_e3 / fn).write_bytes((win_d / fn).read_bytes())
        np.ones(8, dtype=np.uint8).tofile(win_d / "is_mover.u8")
        np.ones(8, dtype=np.uint8).tofile(native_e3 / "is_mover.u8")
        (native_e3 / "meta.json").write_text(
            json.dumps({
                "set": "field",
                "base": 20000,
                "pimc": "pimc 16/160/10",
                "encoder": "basic_e3",
                "dim": DIM_E3,
                "lab_stride": 4,
                "both_perspectives": True,
                "games": 4,
                "rows": 8,
            }),
            encoding="utf-8",
        )
        al = verify_e3_export_alignment(
            win_d, native_e3, expected_set="field", expected_base=20000, extra_dir=extra_d
        )
        assert al["prefix_bit_identical"] is True and al["extra_bit_identical"] is True
        # Prefix-only subset (first 2 games = 4 rows) also passes and catches a 1-bit extra mismatch.
        sub_e3 = p / "sub_e3"
        sub_e3.mkdir()
        np.concatenate([wx[:4], ex_arr[:4]], axis=1).astype("<f4").tofile(sub_e3 / "X.f32")
        wy[:4].astype("<f4").tofile(sub_e3 / "y.f32")
        wg[:4].tofile(sub_e3 / "game_idx.u32")
        np.ones(4, dtype=np.uint8).tofile(sub_e3 / "is_mover.u8")
        wp[:4].tofile(sub_e3 / "perspective.u8")
        (sub_e3 / "games.tsv").write_text(
            "\n".join((win_d / "games.tsv").read_text(encoding="utf-8").splitlines()[:3]) + "\n",
            encoding="utf-8",
        )
        (sub_e3 / "meta.json").write_text(
            json.dumps({
                "set": "field",
                "base": 20000,
                "pimc": "pimc 16/160/10",
                "encoder": "basic_e3",
                "dim": DIM_E3,
                "lab_stride": 4,
                "both_perspectives": True,
                "games": 2,
                "rows": 4,
            }),
            encoding="utf-8",
        )
        al_sub = verify_e3_export_alignment(
            win_d, sub_e3, expected_set="field", expected_base=20000, extra_dir=extra_d, prefix_only=True
        )
        assert al_sub["n_rows_checked"] == 4 and al_sub["extra_bit_identical"] is True
        bad_sub_x = np.fromfile(sub_e3 / "X.f32", dtype="<f4").reshape(4, DIM_E3).copy()
        bad_sub_x[1, DIM + 3] += 0.5
        bad_sub_x.astype("<f4").tofile(sub_e3 / "X.f32")
        try:
            verify_e3_export_alignment(
                win_d, sub_e3, expected_set="field", expected_base=20000, extra_dir=extra_d, prefix_only=True
            )
            raise AssertionError("expected E3 extra bit mismatch rejection")
        except ValueError as e:
            assert "extra bit mismatch" in str(e), f"unexpected err: {e}"

        # Exercise the VRAM-resident GPU training path whenever a ROCm/CUDA GPU is available.
        e3_cuda_met = None
        if torch.cuda.is_available():
            gpu_m, gpu_means, gpu_stds, e3_cuda_met = train_model(
                e3_tr, y_tr, e3_va, y_va, "mlp", 256, seed=1, batch_size=256,
                dropout=0.2, max_epochs=5, min_steps=100, device_str="cuda",
            )
            assert e3_cuda_met["dim"] == DIM_E3 and e3_cuda_met["dropout"] == 0.2
            assert abs(e3_cuda_met["best_val_ce"] - e3_met["best_val_ce"]) < 0.02, (
                f"GPU vs CPU val CE diverged: gpu={e3_cuda_met['best_val_ce']} cpu={e3_met['best_val_ce']}"
            )
            export_model(gpu_m, gpu_means, gpu_stds, p / "mlp_e3_gpu.awgt", encoder="basic_e3", awgt_version=AWGT_VERSION_V2)
            assert (p / "mlp_e3_gpu.awgt").stat().st_size == 28 + 4 * (2 * DIM_E3 + 256 * DIM_E3 + 512 + 1)

        # A2.5b guards: exact rep-range parsing, multi-source training/val selection,
        # burst_phase == 1 exclusion, burst_phase == 2 evaluation, vsearch_alpha blend,
        # train/val overlap rejection, base/model_sha guards, and load_awgt round-trip.
        assert parse_rep_ranges("0..6,8..14") == [(0, 6), (8, 14)]
        assert parse_rep_ranges("none") == [] and parse_rep_ranges("") == []
        try:
            parse_rep_ranges("0..8,6..12")
            raise AssertionError("expected overlapping rep range rejection")
        except ValueError as e:
            assert "overlapping" in str(e)

        op_f = p / "op_field"
        op_f.mkdir()
        # 8 seat-balanced games: reps 0,1 (pure train), 6,7 (pure val),
        # 8,9 (burst train), 14,15 (burst val).
        op_specs = [
            (0, "win", "0", False),
            (1, "win", "1", False),
            (6, "win", "1", False),
            (7, "win", "0", False),
            (8, "win", "0", True),
            (9, "win", "1", True),
            (14, "draw", "-", True),
            (15, "win", "0", True),
        ]
        op_rows_per_game = 8  # 4 decisions x 2 perspectives
        op_n = len(op_specs) * op_rows_per_game
        op_x = rng.normal(0.0, 1.0, size=(op_n, DIM_E3)).astype(np.float32)
        op_y = np.full((op_n,), 0.8, dtype=np.float32)  # synthetic V_search
        op_g = np.repeat(np.arange(len(op_specs), dtype="<u4"), op_rows_per_game)
        op_p = np.tile(np.array([0, 1], dtype=np.uint8), op_n // 2)
        op_bp = np.concatenate([
            np.array([4, 4, 1, 1, 2, 2, 3, 3], dtype=np.uint8) if is_b else np.zeros(8, dtype=np.uint8)
            for _r, _e, _w, is_b in op_specs
        ])
        op_hv = np.where(op_bp == 1, 0, 1).astype(np.uint8)
        op_x.astype("<f4").tofile(op_f / "X.f32")
        op_y.astype("<f4").tofile(op_f / "y.f32")
        op_g.tofile(op_f / "game_idx.u32")
        op_p.tofile(op_f / "perspective.u8")
        op_bp.tofile(op_f / "burst_phase.u8")
        op_hv.tofile(op_f / "has_vsearch.u8")
        op_lines = ["game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows"]
        for gi, (rep, ending, winner, _is_b) in enumerate(op_specs):
            s0, s1 = (0, 1) if rep % 2 == 0 else (1, 0)
            op_lines.append(f"{gi}\tfield:0:{rep}\tfield\t0\t{rep}\t{s0}\t{s1}\t{ending}\t{winner}\t8")
        (op_f / "games.tsv").write_text("\n".join(op_lines) + "\n", encoding="utf-8")
        sp_sha = "c" * 64
        (op_f / "meta.json").write_text(
            json.dumps({
                "set": "field",
                "base": 29000,
                "pimc": "pimc none",
                "model_sha": sp_sha,
                "burst": "burst rep>=8/len=25/max=1110",
                "has_burst_phase": True,
                "has_vsearch": True,
                "encoder": "basic_e3",
                "dim": DIM_E3,
                "lab_stride": 4,
                "both_perspectives": True,
                "games": len(op_specs),
                "rows": op_n,
            }),
            encoding="utf-8",
        )

        # Native E3 A2.3 field mock (reps 0, 1 active + reps 30, 31 val).
        a23_f = p / "a23_field_e3"
        a23_f.mkdir()
        a23_x = rng.normal(0.0, 1.0, size=(8, DIM_E3)).astype(np.float32)
        a23_y = np.full((8,), 0.3, dtype=np.float32)
        a23_g = np.array([0, 0, 1, 1, 2, 2, 3, 3], dtype="<u4")
        a23_p = np.array([0, 1, 0, 1, 0, 1, 0, 1], dtype=np.uint8)
        a23_x.astype("<f4").tofile(a23_f / "X.f32")
        a23_y.astype("<f4").tofile(a23_f / "y.f32")
        a23_g.tofile(a23_f / "game_idx.u32")
        a23_p.tofile(a23_f / "perspective.u8")
        (a23_f / "games.tsv").write_text(
            "game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows\n"
            "0\tfield:0:0\tfield\t0\t0\t0\t1\twin\t0\t2\n"
            "1\tfield:0:1\tfield\t0\t1\t1\t0\twin\t1\t2\n"
            "2\tfield:0:30\tfield\t0\t30\t0\t1\twin\t0\t2\n"
            "3\tfield:0:31\tfield\t0\t31\t1\t0\twin\t1\t2\n",
            encoding="utf-8",
        )
        (a23_f / "meta.json").write_text(
            json.dumps({
                "set": "field",
                "base": 20000,
                "pimc": "pimc 16/160/10",
                "encoder": "basic_e3",
                "dim": DIM_E3,
                "lab_stride": 4,
                "both_perspectives": True,
                "games": 4,
                "rows": 8,
            }),
            encoding="utf-8",
        )

        # Mixed selection: 28 on-policy train rows (16 pure + 12 burst, excluding 4 phase-1 rows)
        # + 4 A2.3 train rows (reps 0..2) = 32 train rows; 28 on-policy val rows (excluding 4 phase-1);
        # 4 phase-2 handover val rows.
        mx_tr, my_tr, mx_va, my_va, mx_ev, mx_info = select_mixed_train_and_val(
            onpolicy_field_dir=op_f,
            onpolicy_capsule_dir=None,
            onpolicy_field_train_reps=[(0, 2), (8, 10)],
            onpolicy_field_val_reps=[(6, 8), (14, 16)],
            onpolicy_capsule_train_reps=[],
            onpolicy_capsule_val_reps=[],
            a23_field_dir=a23_f,
            a23_field_train_reps=[(0, 2)],
            a23_field_val_reps=[(30, 32)],
            expected_model_sha=sp_sha,
        )
        assert mx_tr.shape == (32, DIM_E3), mx_tr.shape
        assert mx_va.shape == (28, DIM_E3), mx_va.shape
        assert mx_ev["val_onpolicy_phase2"][0].shape == (4, DIM_E3)
        assert mx_ev["val_a23_combined"][0].shape == (4, DIM_E3)
        assert mx_info["sources"]["onpolicy_field"]["train_phase_rows_all"]["1"] == 4
        # Pure on-policy (E3_ON100 mode, zero A2.3 training reps) works and still builds A2.3 val!
        on_tr, on_y_blend, _, _, _, _ = select_mixed_train_and_val(
            onpolicy_field_dir=op_f,
            onpolicy_capsule_dir=None,
            onpolicy_field_train_reps=[(0, 2), (8, 10)],
            onpolicy_field_val_reps=[(6, 8), (14, 16)],
            onpolicy_capsule_train_reps=[],
            onpolicy_capsule_val_reps=[],
            a23_field_dir=a23_f,
            a23_field_train_reps=[],
            a23_field_val_reps=[(30, 32)],
            expected_model_sha=sp_sha,
            vsearch_alpha=0.25,
        )
        assert on_tr.shape == (28, DIM_E3)
        # g0 winner=0 -> persp0 y_win=1.0 -> blend 0.75*1.0 + 0.25*0.8 = 0.95; persp1 y_win=0.0 -> 0.20.
        assert abs(float(on_y_blend[0]) - 0.95) < 1e-5 and abs(float(on_y_blend[1]) - 0.20) < 1e-5
        # Guard 1: train_reps passed without its directory MUST fail loudly.
        try:
            select_mixed_train_and_val(
                onpolicy_field_dir=op_f,
                onpolicy_capsule_dir=None,
                onpolicy_field_train_reps=[(0, 2)],
                onpolicy_field_val_reps=[(6, 8)],
                onpolicy_capsule_train_reps=[],
                onpolicy_capsule_val_reps=[],
                a23_field_dir=None,
                a23_field_train_reps=[(0, 2)],
                expected_model_sha=sp_sha,
            )
            raise AssertionError("expected missing a23_field_dir rejection")
        except ValueError as e:
            assert "without --a23-field-dir" in str(e), f"unexpected err: {e}"
        # Guard 2: missing expected_model_sha when verify_meta=True MUST fail loudly.
        try:
            select_mixed_train_and_val(
                onpolicy_field_dir=op_f,
                onpolicy_capsule_dir=None,
                onpolicy_field_train_reps=[(0, 2)],
                onpolicy_field_val_reps=[(6, 8)],
                onpolicy_capsule_train_reps=[],
                onpolicy_capsule_val_reps=[],
                expected_model_sha=None,
            )
            raise AssertionError("expected missing expected_model_sha rejection")
        except ValueError as e:
            assert "expected_model_sha is required" in str(e), f"unexpected err: {e}"
        # Guard 3: seat-unbalanced (odd) field rep slice MUST fail loudly.
        try:
            select_mixed_train_and_val(
                onpolicy_field_dir=op_f,
                onpolicy_capsule_dir=None,
                onpolicy_field_train_reps=[(0, 1)],
                onpolicy_field_val_reps=[(6, 8)],
                onpolicy_capsule_train_reps=[],
                onpolicy_capsule_val_reps=[],
                expected_model_sha=sp_sha,
            )
            raise AssertionError("expected odd field rep slice rejection")
        except ValueError as e:
            assert "seat-unbalanced" in str(e), f"unexpected err: {e}"
        # Guard 4: exclude_burst_phases without burst_phase.u8 MUST fail loudly.
        try:
            ExportedSplit(a23_f, dim=DIM_E3).rows_for_games(
                np.array([0], dtype=np.uint32), target="winner", exclude_burst_phases=(1,)
            )
            raise AssertionError("expected missing burst_phase.u8 rejection")
        except ValueError as e:
            assert "missing burst_phase.u8" in str(e), f"unexpected err: {e}"
        # Guard 5: over-long sidecar file (+1 trailing byte) MUST fail loudly.
        bad_bp = op_f / "burst_phase.u8"
        orig_bp = bad_bp.read_bytes()
        bad_bp.write_bytes(orig_bp + b"\x00")
        try:
            ExportedSplit(op_f, dim=DIM_E3)
            raise AssertionError("expected over-long burst_phase.u8 rejection")
        except ValueError as e:
            assert "size " in str(e) and "!= expected" in str(e), f"unexpected err: {e}"
        finally:
            bad_bp.write_bytes(orig_bp)
        # Overlap between train and val reps MUST fail loudly.
        try:
            select_mixed_train_and_val(
                onpolicy_field_dir=op_f,
                onpolicy_capsule_dir=None,
                onpolicy_field_train_reps=[(0, 2), (6, 8)],
                onpolicy_field_val_reps=[(6, 8)],
                onpolicy_capsule_train_reps=[],
                onpolicy_capsule_val_reps=[],
                expected_model_sha=sp_sha,
            )
            raise AssertionError("expected train/val rep overlap rejection")
        except ValueError as e:
            assert "overlap" in str(e)
        # Wrong expected_model_sha MUST fail loudly.
        try:
            select_mixed_train_and_val(
                onpolicy_field_dir=op_f,
                onpolicy_capsule_dir=None,
                onpolicy_field_train_reps=[(0, 2)],
                onpolicy_field_val_reps=[(6, 8)],
                onpolicy_capsule_train_reps=[],
                onpolicy_capsule_val_reps=[],
                expected_model_sha="d" * 64,
            )
            raise AssertionError("expected model_sha mismatch rejection")
        except ValueError as e:
            assert "model_sha" in str(e)
        # load_awgt round-trip parity check on BasicE3 MLP.
        ld_m, ld_means, ld_stds, ld_enc = load_awgt(p / "mlp_e3.awgt")
        assert ld_enc == "basic_e3"
        m_orig = eval_metrics(e3_m, e3_va[:64], y_va[:64], e3_means, e3_stds)
        m_load = eval_metrics(ld_m, e3_va[:64], y_va[:64], ld_means, ld_stds)
        assert abs(m_orig["ce"] - m_load["ce"]) < 1e-6, (m_orig, m_load)
    out_smoke = {"smoke": "OK", "linear": lin_met, "mlp": mlp_met, "e3_drop02": e3_met}
    if e3_cuda_met is not None:
        out_smoke["e3_drop02_cuda"] = e3_cuda_met
    print(json.dumps(out_smoke, indent=2))


def _combine_metrics(ef_m: dict, ec_m: dict) -> dict:
    nf, nc = ef_m["n_rows"], ec_m["n_rows"]
    nt = nf + nc
    return {
        "ce": (ef_m["ce"] * nf + ec_m["ce"] * nc) / nt,
        "self_entropy": (ef_m["self_entropy"] * nf + ec_m["self_entropy"] * nc) / nt,
        "excess_ce": (ef_m["excess_ce"] * nf + ec_m["excess_ce"] * nc) / nt,
        "brier": (ef_m["brier"] * nf + ec_m["brier"] * nc) / nt,
        "n_rows": nt,
    }


def cmd_train(args: argparse.Namespace) -> None:
    x_tr, y_tr, x_va, y_va, split_info = select_train_and_val(
        args.field_dir,
        args.capsule_dir,
        args.n_field_games,
        field_active_max_rep=args.field_active_max_rep,
        capsule_active_max_rep=args.capsule_active_max_rep,
        target=args.target,
        expected_encoder=args.encoder,
        extra_field_dir=args.extra_field_dir,
        extra_capsule_dir=args.extra_capsule_dir,
    )
    model, means, stds, metrics = train_model(
        x_tr,
        y_tr,
        x_va,
        y_va,
        model_kind=args.model,
        hidden=args.hidden,
        seed=args.seed,
        batch_size=args.batch_size,
        lr=args.lr,
        weight_decay=args.weight_decay,
        dropout=args.dropout,
        patience=args.patience,
        min_delta=args.min_delta,
        max_epochs=args.max_epochs,
        min_steps=args.min_steps,
        device_str=args.device,
    )
    export_model(model, means, stds, args.out, encoder=args.encoder, awgt_version=AWGT_VERSION_V2)
    out = {**split_info, **metrics, "out": str(args.out)}
    dim = ENCODER_DIMS[args.encoder]
    ef_m = ec_m = ef_y16 = ec_y16 = ef_win = ec_win = None
    if args.eval_field_dir is not None:
        validate_export_meta(
            args.eval_field_dir, expected_set="field", expected_base=22000, expected_encoder=args.encoder
        )
        ef = ExportedSplit(args.eval_field_dir, dim=dim)
        x_ef = ef.all_features()
        ef_y16 = eval_metrics(model, x_ef, ef.all_targets("y16"), means, stds)
        ef_win = eval_metrics(model, x_ef, ef.all_targets("winner"), means, stds)
        ef_m = ef_y16 if args.target == "y16" else ef_win
        out["heldout_field"] = ef_m
        out["heldout_field_y16"] = ef_y16
        out["heldout_field_winner"] = ef_win
    if args.eval_capsule_dir is not None:
        validate_export_meta(
            args.eval_capsule_dir, expected_set="capsule", expected_base=23000, expected_encoder=args.encoder
        )
        ec = ExportedSplit(args.eval_capsule_dir, dim=dim)
        x_ec = ec.all_features()
        ec_y16 = eval_metrics(model, x_ec, ec.all_targets("y16"), means, stds)
        ec_win = eval_metrics(model, x_ec, ec.all_targets("winner"), means, stds)
        ec_m = ec_y16 if args.target == "y16" else ec_win
        out["heldout_capsule"] = ec_m
        out["heldout_capsule_y16"] = ec_y16
        out["heldout_capsule_winner"] = ec_win
    if ef_m is not None and ec_m is not None:
        out["heldout_combined"] = _combine_metrics(ef_m, ec_m)
        out["heldout_combined_y16"] = _combine_metrics(ef_y16, ec_y16)
        out["heldout_combined_winner"] = _combine_metrics(ef_win, ec_win)
    print(json.dumps(out, indent=2))


def cmd_train_mix(args: argparse.Namespace) -> None:
    x_tr, y_tr, x_va, y_va, extra_evals, split_info = select_mixed_train_and_val(
        onpolicy_field_dir=args.onpolicy_field_dir,
        onpolicy_capsule_dir=args.onpolicy_capsule_dir,
        onpolicy_field_train_reps=parse_rep_ranges(args.onpolicy_field_train_reps),
        onpolicy_field_val_reps=parse_rep_ranges(args.onpolicy_field_val_reps),
        onpolicy_capsule_train_reps=parse_rep_ranges(args.onpolicy_capsule_train_reps),
        onpolicy_capsule_val_reps=parse_rep_ranges(args.onpolicy_capsule_val_reps),
        a23_field_dir=args.a23_field_dir,
        a23_capsule_dir=args.a23_capsule_dir,
        extra_a23_field_dir=args.extra_a23_field_dir,
        extra_a23_capsule_dir=args.extra_a23_capsule_dir,
        a23_field_train_reps=parse_rep_ranges(args.a23_field_train_reps),
        a23_field_val_reps=parse_rep_ranges(args.a23_field_val_reps),
        a23_capsule_train_reps=parse_rep_ranges(args.a23_capsule_train_reps),
        a23_capsule_val_reps=parse_rep_ranges(args.a23_capsule_val_reps),
        encoder=args.encoder,
        expected_model_sha=args.expected_model_sha,
        vsearch_alpha=args.vsearch_alpha,
    )
    model, means, stds, metrics = train_model(
        x_tr,
        y_tr,
        x_va,
        y_va,
        model_kind=args.model,
        hidden=args.hidden,
        seed=args.seed,
        batch_size=args.batch_size,
        lr=args.lr,
        weight_decay=args.weight_decay,
        dropout=args.dropout,
        patience=args.patience,
        min_delta=args.min_delta,
        max_epochs=args.max_epochs,
        min_steps=args.min_steps,
        device_str=args.device,
    )
    export_model(model, means, stds, args.out, encoder=args.encoder, awgt_version=AWGT_VERSION_V2)
    out = {**split_info, **metrics, "out": str(args.out)}
    out["val_onpolicy_combined"] = eval_metrics(model, x_va, y_va, means, stds)
    for key, (xe, ye) in extra_evals.items():
        out[key] = eval_metrics(model, xe, ye, means, stds)

    dim = ENCODER_DIMS[args.encoder]
    sf_win = sc_win = None
    if args.sampled_field_dir is not None:
        validate_export_meta(
            args.sampled_field_dir, expected_set="field", expected_base=25000, expected_encoder=args.encoder
        )
        sf = ExportedSplit(args.sampled_field_dir, dim=dim)
        sf_win = eval_metrics(model, sf.all_features(), sf.all_targets("winner"), means, stds)
        out["val_sampled_25k_field"] = sf_win
    if args.sampled_capsule_dir is not None:
        validate_export_meta(
            args.sampled_capsule_dir, expected_set="capsule", expected_base=26000, expected_encoder=args.encoder
        )
        sc = ExportedSplit(args.sampled_capsule_dir, dim=dim)
        sc_win = eval_metrics(model, sc.all_features(), sc.all_targets("winner"), means, stds)
        out["val_sampled_26k_capsule"] = sc_win
    if sf_win is not None and sc_win is not None:
        out["val_sampled_25k26k_combined"] = _combine_metrics(sf_win, sc_win)

    ef_win = ec_win = None
    if args.eval_field_dir is not None:
        validate_export_meta(
            args.eval_field_dir, expected_set="field", expected_base=22000, expected_encoder=args.encoder
        )
        ef = ExportedSplit(args.eval_field_dir, dim=dim)
        x_ef = ef.all_features()
        ef_win = eval_metrics(model, x_ef, ef.all_targets("winner"), means, stds)
        out["heldout_field_winner"] = ef_win
    if args.eval_capsule_dir is not None:
        validate_export_meta(
            args.eval_capsule_dir, expected_set="capsule", expected_base=23000, expected_encoder=args.encoder
        )
        ec = ExportedSplit(args.eval_capsule_dir, dim=dim)
        x_ec = ec.all_features()
        ec_win = eval_metrics(model, x_ec, ec.all_targets("winner"), means, stds)
        out["heldout_capsule_winner"] = ec_win
    if ef_win is not None and ec_win is not None:
        out["heldout_combined_winner"] = _combine_metrics(ef_win, ec_win)
    print(json.dumps(out, indent=2))


def cmd_eval_model(args: argparse.Namespace) -> None:
    model, means, stds, encoder = load_awgt(args.model_path)
    # Reuse ExportedSplit directly so eval-model works with zero training rows.
    dim = ENCODER_DIMS[encoder]
    out: dict = {"model_path": str(args.model_path), "encoder": encoder}
    va_xs, va_ys, p2_xs, p2_ys = [], [], [], []
    op_f_sha = op_c_sha = None
    if args.onpolicy_field_dir is not None:
        op_f_meta = validate_export_meta(
            args.onpolicy_field_dir,
            expected_set="field",
            expected_base=29000,
            expected_pimc="pimc none",
            expected_encoder=encoder,
            expected_model_sha=args.expected_model_sha,
            require_burst_phase=True,
        )
        op_f_sha = op_f_meta.get("model_sha")
        opf = ExportedSplit(args.onpolicy_field_dir, dim=dim)
        ids = _game_ids_in_reps(opf.games, parse_rep_ranges(args.onpolicy_field_val_reps), "onpolicy_field_val")
        xf, yf = opf.rows_for_games(ids, target="winner", exclude_burst_phases=(1,))
        out["val_onpolicy_field"] = eval_metrics(model, xf, yf, means, stds)
        va_xs.append(xf)
        va_ys.append(yf)
        xp2, yp2 = opf.rows_for_games(ids, target="winner", only_burst_phases=(2,))
        if len(yp2) > 0:
            out["val_onpolicy_field_phase2"] = eval_metrics(model, xp2, yp2, means, stds)
            p2_xs.append(xp2)
            p2_ys.append(yp2)
    if args.onpolicy_capsule_dir is not None:
        op_c_meta = validate_export_meta(
            args.onpolicy_capsule_dir,
            expected_set="capsule",
            expected_base=30000,
            expected_pimc="pimc none",
            expected_encoder=encoder,
            expected_model_sha=args.expected_model_sha,
            require_burst_phase=True,
        )
        op_c_sha = op_c_meta.get("model_sha")
        if op_f_sha is not None and op_f_sha != op_c_sha:
            raise ValueError(f"onpolicy field model_sha {op_f_sha!r} != capsule model_sha {op_c_sha!r}")
        opc = ExportedSplit(args.onpolicy_capsule_dir, dim=dim)
        ids = _game_ids_in_reps(opc.games, parse_rep_ranges(args.onpolicy_capsule_val_reps), "onpolicy_capsule_val")
        xc, yc = opc.rows_for_games(ids, target="winner", exclude_burst_phases=(1,))
        out["val_onpolicy_capsule"] = eval_metrics(model, xc, yc, means, stds)
        va_xs.append(xc)
        va_ys.append(yc)
        xp2, yp2 = opc.rows_for_games(ids, target="winner", only_burst_phases=(2,))
        if len(yp2) > 0:
            out["val_onpolicy_capsule_phase2"] = eval_metrics(model, xp2, yp2, means, stds)
            p2_xs.append(xp2)
            p2_ys.append(yp2)
    if va_xs:
        out["val_onpolicy_combined"] = eval_metrics(
            model, np.concatenate(va_xs, axis=0), np.concatenate(va_ys, axis=0), means, stds
        )
    if p2_xs:
        out["val_onpolicy_phase2"] = eval_metrics(
            model, np.concatenate(p2_xs, axis=0), np.concatenate(p2_ys, axis=0), means, stds
        )
    sf_win = sc_win = None
    if args.sampled_field_dir is not None:
        validate_export_meta(args.sampled_field_dir, expected_set="field", expected_base=25000, expected_encoder=encoder)
        sf = ExportedSplit(args.sampled_field_dir, dim=dim)
        sf_win = eval_metrics(model, sf.all_features(), sf.all_targets("winner"), means, stds)
        out["val_sampled_25k_field"] = sf_win
    if args.sampled_capsule_dir is not None:
        validate_export_meta(args.sampled_capsule_dir, expected_set="capsule", expected_base=26000, expected_encoder=encoder)
        sc = ExportedSplit(args.sampled_capsule_dir, dim=dim)
        sc_win = eval_metrics(model, sc.all_features(), sc.all_targets("winner"), means, stds)
        out["val_sampled_26k_capsule"] = sc_win
    if sf_win is not None and sc_win is not None:
        out["val_sampled_25k26k_combined"] = _combine_metrics(sf_win, sc_win)
    a23_xs, a23_ys = [], []
    if args.a23_field_dir is not None:
        base_enc = "computed_pt" if args.extra_a23_field_dir is not None else encoder
        fm = validate_export_meta(args.a23_field_dir, expected_set="field", expected_base=20000, expected_encoder=base_enc)
        if args.extra_a23_field_dir is not None:
            validate_extra_sidecar_meta(fm, args.extra_a23_field_dir)
        af = ExportedSplit(args.a23_field_dir, dim=dim, extra_dir=args.extra_a23_field_dir)
        ids = _game_ids_in_reps(af.games, parse_rep_ranges(args.a23_field_val_reps), "a23_field_val")
        xaf, yaf = af.rows_for_games(ids, target="winner")
        out["val_a23_field"] = eval_metrics(model, xaf, yaf, means, stds)
        a23_xs.append(xaf)
        a23_ys.append(yaf)
    if args.a23_capsule_dir is not None:
        base_enc = "computed_pt" if args.extra_a23_capsule_dir is not None else encoder
        cm = validate_export_meta(args.a23_capsule_dir, expected_set="capsule", expected_base=21000, expected_encoder=base_enc)
        if args.extra_a23_capsule_dir is not None:
            validate_extra_sidecar_meta(cm, args.extra_a23_capsule_dir)
        ac = ExportedSplit(args.a23_capsule_dir, dim=dim, extra_dir=args.extra_a23_capsule_dir)
        ids = _game_ids_in_reps(ac.games, parse_rep_ranges(args.a23_capsule_val_reps), "a23_capsule_val")
        xac, yac = ac.rows_for_games(ids, target="winner")
        out["val_a23_capsule"] = eval_metrics(model, xac, yac, means, stds)
        a23_xs.append(xac)
        a23_ys.append(yac)
    if a23_xs:
        out["val_a23_combined"] = eval_metrics(
            model, np.concatenate(a23_xs, axis=0), np.concatenate(a23_ys, axis=0), means, stds
        )
    print(json.dumps(out, indent=2))


def cmd_label_optimism(field_dir: Path, max_rep: int) -> None:
    """Measure mover label optimism on the active training pool ONLY:
    compares the mover's mean soft PIMC label against the mover's realized
    game outcome (win=1, draw=0.5, loss=0, excluding cap/wall/stuck)."""
    validate_export_meta(field_dir, expected_set="field", expected_base=20000)
    winners: dict[int, float | None] = {}
    active_ids: set[int] = set()
    with open(field_dir / "games.tsv", encoding="utf-8") as f:
        for row in csv.DictReader(f, delimiter="\t"):
            gid = int(row["game_idx"])
            rep = int(row["rep"])
            if rep > max_rep:
                continue
            active_ids.add(gid)
            ending = row["ending"]
            w = row["winner"]
            if ending == "win":
                winners[gid] = int(w)
            elif ending == "draw":
                winners[gid] = -1
            else:
                winners[gid] = None

    sp = ExportedSplit(field_dir)
    is_mover = np.memmap(field_dir / "is_mover.u8", dtype=np.uint8, mode="r", shape=(sp.n_rows,))
    persp = np.memmap(field_dir / "perspective.u8", dtype=np.uint8, mode="r", shape=(sp.n_rows,))

    label_sum = 0.0
    win_sum = 0.0
    n_decided = 0
    for idx in range(sp.n_rows):
        if is_mover[idx] != 1:
            continue
        gid = int(sp.game_idx[idx])
        if gid not in active_ids:
            continue
        w = winners.get(gid)
        if w is None:
            continue
        label_sum += float(sp.y[idx])
        if w == -1:
            win_sum += 0.5
        elif w == int(persp[idx]):
            win_sum += 1.0
        n_decided += 1

    mean_label = label_sum / max(1, n_decided)
    mean_realized = win_sum / max(1, n_decided)
    print(json.dumps({
        "active_max_rep": max_rep,
        "decided_mover_rows": n_decided,
        "mean_mover_label": mean_label,
        "mean_mover_realized_points": mean_realized,
        "optimism_gap": mean_label - mean_realized,
    }, indent=2))


def _open_feature_memmaps(
    directory: Path, dim: int = DIM, extra_dir: Path | None = None
) -> tuple[list[dict], np.memmap, np.memmap | None, np.memmap]:
    """Open ONLY games.tsv, X.f32 (plus optional X_extra.f32), and game_idx.u32 (never y.f32)."""
    games: list[dict] = []
    with open(directory / "games.tsv", encoding="utf-8") as f:
        for row in csv.DictReader(f, delimiter="\t"):
            games.append({
                "game_idx": int(row["game_idx"]),
                "pair_or_deck": int(row["pair_or_deck"]),
                "rep": int(row["rep"]),
                "n_rows": int(row["n_rows"]),
            })
    n_rows = sum(g["n_rows"] for g in games)
    base_dim = DIM if extra_dir is not None else dim
    x_mm = np.memmap(directory / "X.f32", dtype="<f4", mode="r", shape=(n_rows, base_dim))
    ex_mm = (
        np.memmap(extra_dir / "X_extra.f32", dtype="<f4", mode="r", shape=(n_rows, DIM_E3_EXTRA))
        if extra_dir is not None
        else None
    )
    g_mm = np.memmap(directory / "game_idx.u32", dtype="<u4", mode="r", shape=(n_rows,))
    return games, x_mm, ex_mm, g_mm


def _stream_column_stats(
    sources: list[tuple[np.memmap, np.memmap | None, np.memmap, np.ndarray]],
    dim: int = DIM,
    chunk_rows: int = 262_144,
) -> tuple[int, np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """Streaming parallel-batch (Chan's algorithm) column min/max/mean/std in float64.
    Never materializes the full dataset in memory."""
    count = 0
    mean = np.zeros(dim, dtype=np.float64)
    m2 = np.zeros(dim, dtype=np.float64)
    mins = np.full(dim, np.inf, dtype=np.float64)
    maxs = np.full(dim, -np.inf, dtype=np.float64)

    for x_mm, ex_mm, g_mm, game_ids in sources:
        if len(game_ids) == 0:
            continue
        id_set = np.sort(game_ids)
        total = len(g_mm)
        for start in range(0, total, chunk_rows):
            end = min(total, start + chunk_rows)
            g_chunk = g_mm[start:end]
            idx = np.searchsorted(id_set, g_chunk)
            mask = (idx < len(id_set)) & (id_set[np.minimum(idx, len(id_set) - 1)] == g_chunk)
            if not np.any(mask):
                continue
            if ex_mm is None:
                xb = np.asarray(x_mm[start:end][mask], dtype=np.float64)
            else:
                xb = np.concatenate(
                    [
                        np.asarray(x_mm[start:end][mask], dtype=np.float64),
                        np.asarray(ex_mm[start:end][mask], dtype=np.float64),
                    ],
                    axis=1,
                )
            nb = len(xb)
            b_mean = xb.mean(axis=0)
            b_m2 = ((xb - b_mean) ** 2).sum(axis=0)
            mins = np.minimum(mins, xb.min(axis=0))
            maxs = np.maximum(maxs, xb.max(axis=0))
            if count == 0:
                count = nb
                mean = b_mean
                m2 = b_m2
            else:
                delta = b_mean - mean
                new_count = count + nb
                mean = mean + delta * (nb / new_count)
                m2 = m2 + b_m2 + (delta ** 2) * (count * nb / new_count)
                count = new_count

    stds = np.sqrt(m2 / max(1, count))
    return count, mins, maxs, mean, stds


def compute_feature_stats(
    field_dir: Path,
    capsule_dir: Path | None = None,
    field_max_rep: int = FIELD_ACTIVE_MAX_REP,
    capsule_max_rep: int = CAPSULE_ACTIVE_MAX_REP,
    subset_sizes: list[int] | None = None,
    std_floor: float = STD_FLOOR,
    verify_meta: bool = True,
    expected_encoder: str = "printed_pt",
    extra_field_dir: Path | None = None,
    extra_capsule_dir: Path | None = None,
) -> dict:
    """Label-free feature variance audit matching `select_train_and_val` +
    `fit_standardizer` (pooling active field + proportional active capsule games):
    opens ONLY meta.json, games.tsv, game_idx.u32, and X.f32 (never y.f32), and
    streams in chunks to avoid copying the full dataset into float64 RAM."""
    dim = ENCODER_DIMS[expected_encoder]
    if extra_field_dir is not None or extra_capsule_dir is not None:
        if expected_encoder != "basic_e3":
            raise ValueError("--extra-*-dir is valid only with --encoder basic_e3")
        if extra_field_dir is None or (capsule_dir is not None and extra_capsule_dir is None):
            raise ValueError("sidecar basic_e3 mode requires --extra-field-dir (and --extra-capsule-dir when --capsule-dir is set)")
    base_enc_for_meta = "computed_pt" if extra_field_dir is not None else expected_encoder
    if verify_meta:
        fm = validate_export_meta(
            field_dir, expected_set="field", expected_base=20000, expected_encoder=base_enc_for_meta
        )
        if extra_field_dir is not None:
            validate_extra_sidecar_meta(fm, extra_field_dir)
        if capsule_dir is not None:
            cm = validate_export_meta(
                capsule_dir, expected_set="capsule", expected_base=21000, expected_encoder=base_enc_for_meta
            )
            if extra_capsule_dir is not None:
                validate_extra_sidecar_meta(cm, extra_capsule_dir)

    rng = np.random.default_rng(SUBSET_ORDER_SEED)
    f_games, f_x, f_ex, f_g = _open_feature_memmaps(field_dir, dim=dim, extra_dir=extra_field_dir)
    f_active = _canonical_active_game_ids(f_games, field_max_rep)
    f_order = rng.permutation(f_active)

    c_x = c_ex = c_g = c_order = None
    c_active_len = 0
    if capsule_dir is not None:
        c_games, c_x, c_ex, c_g = _open_feature_memmaps(capsule_dir, dim=dim, extra_dir=extra_capsule_dir)
        c_active = _canonical_active_game_ids(c_games, capsule_max_rep)
        c_active_len = len(c_active)
        c_order = rng.permutation(c_active)

    if subset_sizes is None:
        subset_sizes = sorted({min(500, len(f_active)), len(f_active)})

    reports = []
    for k in subset_sizes:
        if k > len(f_active):
            continue
        sources: list[tuple[np.memmap, np.memmap | None, np.memmap, np.ndarray]] = [(f_x, f_ex, f_g, f_order[:k])]
        n_cap = 0
        if c_order is not None and c_x is not None and c_g is not None:
            n_cap = min(c_active_len, round(k * c_active_len / max(1, len(f_active))))
            sources.append((c_x, c_ex, c_g, c_order[:n_cap]))

        n_rows, mins, maxs, means, stds = _stream_column_stats(sources, dim=dim)
        below = [
            {
                "col": int(j),
                "min": float(mins[j]),
                "max": float(maxs[j]),
                "mean": float(means[j]),
                "std": float(stds[j]),
            }
            for j in range(dim)
            if stds[j] < std_floor
        ]
        reports.append({
            "n_field_games": int(k),
            "n_capsule_games": int(n_cap),
            "n_rows": int(n_rows),
            "n_constant": int(np.sum(stds == 0.0)),
            "n_below_floor": len(below),
            "below_floor_cols": below,
        })
    return {
        "field_dir": str(field_dir),
        "capsule_dir": str(capsule_dir) if capsule_dir is not None else None,
        "encoder": expected_encoder,
        "field_active_max_rep": field_max_rep,
        "capsule_active_max_rep": capsule_max_rep,
        "std_floor": std_floor,
        "subsets": reports,
    }


PT_FEATURE_COLS = (27, 28, 77, 78)


def _assert_files_byte_identical(a: Path, b: Path, chunk_bytes: int = 1 << 20) -> None:
    if a.stat().st_size != b.stat().st_size:
        raise ValueError(f"{a.name} size mismatch: {a.stat().st_size} != {b.stat().st_size}")
    with open(a, "rb") as fa, open(b, "rb") as fb:
        off = 0
        while True:
            ba = fa.read(chunk_bytes)
            bb = fb.read(chunk_bytes)
            if ba != bb:
                raise ValueError(f"{a.name} differs at byte chunk offset {off}")
            if not ba:
                break
            off += len(ba)


def verify_computed_pt_export_diff(
    printed_dir: Path,
    computed_dir: Path,
    expected_set: str,
    expected_base: int,
    chunk_rows: int = 262_144,
) -> dict:
    """Registered A2.4 export gate: verify that a `computed_pt` export matches
    the corresponding `printed_pt` export byte-for-byte on all sidecar files
    and bit-for-bit on all 119 `X.f32` columns outside `{27, 28, 77, 78}`."""
    mp = validate_export_meta(printed_dir, expected_set=expected_set, expected_base=expected_base, expected_encoder="printed_pt")
    mc = validate_export_meta(computed_dir, expected_set=expected_set, expected_base=expected_base, expected_encoder="computed_pt")
    if mp["games"] != mc["games"] or mp["rows"] != mc["rows"]:
        raise ValueError(f"meta shape mismatch: printed ({mp['games']}, {mp['rows']}) vs computed ({mc['games']}, {mc['rows']})")

    for fname in ("games.tsv", "y.f32", "game_idx.u32", "is_mover.u8", "perspective.u8"):
        _assert_files_byte_identical(printed_dir / fname, computed_dir / fname)

    n_rows = int(mp["rows"])
    xp = np.memmap(printed_dir / "X.f32", dtype="<u4", mode="r", shape=(n_rows, DIM))
    xc = np.memmap(computed_dir / "X.f32", dtype="<u4", mode="r", shape=(n_rows, DIM))
    other_cols = np.array([c for c in range(DIM) if c not in PT_FEATURE_COLS], dtype=np.int64)
    pt_cols = np.array(PT_FEATURE_COLS, dtype=np.int64)

    rows_changed = 0
    col_changed = {c: 0 for c in PT_FEATURE_COLS}
    for start in range(0, n_rows, chunk_rows):
        end = min(n_rows, start + chunk_rows)
        ap = xp[start:end]
        ac = xc[start:end]
        diff_other = ap[:, other_cols] != ac[:, other_cols]
        if np.any(diff_other):
            bad_pos = np.argwhere(diff_other)[0]
            bad_row = start + int(bad_pos[0])
            bad_col = int(other_cols[bad_pos[1]])
            raise ValueError(f"X.f32 bit mismatch outside PT columns at row {bad_row}, col {bad_col}")
        diff_pt = ap[:, pt_cols] != ac[:, pt_cols]
        rows_changed += int(np.any(diff_pt, axis=1).sum())
        for j, c in enumerate(PT_FEATURE_COLS):
            col_changed[c] += int(diff_pt[:, j].sum())

    return {
        "printed_dir": str(printed_dir),
        "computed_dir": str(computed_dir),
        "set": expected_set,
        "base": expected_base,
        "n_rows": n_rows,
        "other_cols_bit_identical": True,
        "rows_changed_pt_cols": rows_changed,
        "rows_changed_frac": rows_changed / max(1, n_rows),
        "per_col_changed": {str(k): v for k, v in col_changed.items()},
    }


def verify_e3_export_alignment(
    computed_dir: Path,
    e3_dir: Path,
    expected_set: str,
    expected_base: int,
    extra_dir: Path | None = None,
    prefix_only: bool = False,
    chunk_rows: int = 262_144,
) -> dict:
    """Registered A2.5 alignment gate: verify that a native `basic_e3` export
    (`e3_dir`, dim 167) matches `computed_dir` (dim 123) byte-for-byte on all
    sidecars (`games.tsv`, `y.f32`, `game_idx.u32`, `is_mover.u8`, `perspective.u8`)
    and bit-for-bit on `X.f32[:, :123]`, and when `extra_dir` is supplied, also
    matches `extra_dir/X_extra.f32` bit-for-bit on `X.f32[:, 123:]`.

    With `prefix_only=True` (for checking a single native `basic_e3` training
    shard against the leading rows of the full `computed_dir` + `extra_dir`),
    compares the first `e3_games` / `e3_rows` entries."""
    mc = validate_export_meta(computed_dir, expected_set=expected_set, expected_base=expected_base, expected_encoder="computed_pt")
    me = validate_export_meta(e3_dir, expected_set=expected_set, expected_base=expected_base, expected_encoder="basic_e3")
    if extra_dir is not None:
        validate_extra_sidecar_meta(mc, extra_dir)

    n_games_c, n_rows_c = int(mc["games"]), int(mc["rows"])
    n_games_e, n_rows_e = int(me["games"]), int(me["rows"])
    if prefix_only:
        if n_games_e > n_games_c or n_rows_e > n_rows_c or n_rows_e == 0:
            raise ValueError(
                f"invalid prefix shape: e3=({n_games_e}, {n_rows_e}) vs computed=({n_games_c}, {n_rows_c})"
            )
    else:
        if n_games_e != n_games_c or n_rows_e != n_rows_c:
            raise ValueError(
                f"meta shape mismatch: computed=({n_games_c}, {n_rows_c}) vs e3=({n_games_e}, {n_rows_e})"
            )

    # Check games.tsv lines (header + n_games_e rows).
    with open(computed_dir / "games.tsv", encoding="utf-8") as fc, open(e3_dir / "games.tsv", encoding="utf-8") as fe:
        for lineno in range(n_games_e + 1):
            lc = fc.readline()
            le = fe.readline()
            if lc != le:
                raise ValueError(f"games.tsv mismatch at line {lineno + 1}: {lc!r} != {le!r}")
        if not prefix_only and (fc.readline() != "" or fe.readline() != ""):
            raise ValueError("games.tsv length mismatch")

    # Check binary sidecars over the leading n_rows_e rows.
    for fname, elem_bytes in (("y.f32", 4), ("game_idx.u32", 4), ("is_mover.u8", 1), ("perspective.u8", 1)):
        expected_bytes = n_rows_e * elem_bytes
        if not prefix_only:
            _assert_files_byte_identical(computed_dir / fname, e3_dir / fname)
        else:
            with open(computed_dir / fname, "rb") as fc, open(e3_dir / fname, "rb") as fe:
                bc = fc.read(expected_bytes)
                be = fe.read()
                if len(be) != expected_bytes or bc != be:
                    raise ValueError(f"{fname} prefix byte mismatch over {n_rows_e} rows")

    xc = np.memmap(computed_dir / "X.f32", dtype="<u4", mode="r", shape=(n_rows_c, DIM))
    xe = np.memmap(e3_dir / "X.f32", dtype="<u4", mode="r", shape=(n_rows_e, DIM_E3))
    xex = (
        np.memmap(extra_dir / "X_extra.f32", dtype="<u4", mode="r", shape=(n_rows_c, DIM_E3_EXTRA))
        if extra_dir is not None
        else None
    )

    for start in range(0, n_rows_e, chunk_rows):
        end = min(n_rows_e, start + chunk_rows)
        diff_p = xe[start:end, :DIM] != xc[start:end, :]
        if np.any(diff_p):
            bad = np.argwhere(diff_p)[0]
            raise ValueError(f"X.f32 prefix bit mismatch at row {start + int(bad[0])}, col {int(bad[1])}")
        if xex is not None:
            diff_ex = xe[start:end, DIM:] != xex[start:end, :]
            if np.any(diff_ex):
                bad = np.argwhere(diff_ex)[0]
                raise ValueError(
                    f"X.f32 extra bit mismatch at row {start + int(bad[0])}, extra_col {int(bad[1])}"
                )

    return {
        "computed_dir": str(computed_dir),
        "e3_dir": str(e3_dir),
        "extra_dir": str(extra_dir) if extra_dir is not None else None,
        "set": expected_set,
        "base": expected_base,
        "prefix_only": prefix_only,
        "n_games_checked": n_games_e,
        "n_rows_checked": n_rows_e,
        "prefix_bit_identical": True,
        "extra_bit_identical": (True if extra_dir is not None else None),
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("smoke")

    pf = sub.add_parser("parity-fixture")
    pf.add_argument("--out", type=Path, required=True)
    pf.add_argument("--hidden", type=int, default=128)
    pf.add_argument("--n", type=int, default=100)
    pf.add_argument("--seed", type=int, default=20261208)

    lo = sub.add_parser("label-optimism")
    lo.add_argument("--field-dir", type=Path, required=True)
    lo.add_argument("--max-rep", type=int, default=FIELD_ACTIVE_MAX_REP)

    fs = sub.add_parser("feature-stats")
    fs.add_argument("--field-dir", type=Path, required=True)
    fs.add_argument("--capsule-dir", type=Path, default=None)
    fs.add_argument("--extra-field-dir", type=Path, default=None)
    fs.add_argument("--extra-capsule-dir", type=Path, default=None)
    fs.add_argument("--field-max-rep", type=int, default=FIELD_ACTIVE_MAX_REP)
    fs.add_argument("--capsule-max-rep", type=int, default=CAPSULE_ACTIVE_MAX_REP)
    fs.add_argument("--sizes", type=int, nargs="*", default=None)
    fs.add_argument("--encoder", choices=["printed_pt", "computed_pt", "basic_e3"], default="printed_pt")

    de = sub.add_parser("diff-exports")
    de.add_argument("--printed-dir", type=Path, required=True)
    de.add_argument("--computed-dir", type=Path, required=True)
    de.add_argument("--expected-set", choices=["field", "capsule"], required=True)
    de.add_argument("--expected-base", type=int, required=True)

    ve = sub.add_parser("verify-e3-alignment")
    ve.add_argument("--computed-dir", type=Path, required=True)
    ve.add_argument("--e3-dir", type=Path, required=True)
    ve.add_argument("--extra-dir", type=Path, default=None)
    ve.add_argument("--expected-set", choices=["field", "capsule"], required=True)
    ve.add_argument("--expected-base", type=int, required=True)
    ve.add_argument("--prefix-only", action="store_true")

    tr = sub.add_parser("train")
    tr.add_argument("--field-dir", type=Path, required=True)
    tr.add_argument("--capsule-dir", type=Path, default=None)
    tr.add_argument("--extra-field-dir", type=Path, default=None)
    tr.add_argument("--extra-capsule-dir", type=Path, default=None)
    tr.add_argument("--eval-field-dir", type=Path, default=None)
    tr.add_argument("--eval-capsule-dir", type=Path, default=None)
    tr.add_argument("--model", choices=["linear", "mlp"], required=True)
    tr.add_argument("--target", choices=["y16", "winner"], default="y16")
    tr.add_argument("--encoder", choices=["printed_pt", "computed_pt", "basic_e3"], default="printed_pt")
    tr.add_argument("--hidden", type=int, default=128)
    tr.add_argument("--dropout", type=float, default=0.0)
    tr.add_argument("--n-field-games", type=int, required=True)
    tr.add_argument("--seed", type=int, default=0)
    tr.add_argument("--batch-size", type=int, default=1024)
    tr.add_argument("--lr", type=float, default=1e-3)
    tr.add_argument("--weight-decay", type=float, default=1e-4)
    tr.add_argument("--patience", type=int, default=5)
    tr.add_argument("--min-delta", type=float, default=1e-4)
    tr.add_argument("--max-epochs", type=int, default=50)
    tr.add_argument("--min-steps", type=int, default=500)
    tr.add_argument("--field-active-max-rep", type=int, default=FIELD_ACTIVE_MAX_REP)
    tr.add_argument("--capsule-active-max-rep", type=int, default=CAPSULE_ACTIVE_MAX_REP)
    tr.add_argument("--device", default="cpu")
    tr.add_argument("--out", type=Path, required=True)

    tm = sub.add_parser("train-mix")
    tm.add_argument("--onpolicy-field-dir", type=Path, required=True)
    tm.add_argument("--onpolicy-capsule-dir", type=Path, default=None)
    tm.add_argument("--onpolicy-field-train-reps", type=str, required=True)
    tm.add_argument("--onpolicy-field-val-reps", type=str, default="6..8,14..16")
    tm.add_argument("--onpolicy-capsule-train-reps", type=str, default="none")
    tm.add_argument("--onpolicy-capsule-val-reps", type=str, default="200..250,450..500")
    tm.add_argument("--a23-field-dir", type=Path, default=None)
    tm.add_argument("--a23-capsule-dir", type=Path, default=None)
    tm.add_argument("--extra-a23-field-dir", type=Path, default=None)
    tm.add_argument("--extra-a23-capsule-dir", type=Path, default=None)
    tm.add_argument("--a23-field-train-reps", type=str, default="none")
    tm.add_argument("--a23-field-val-reps", type=str, default="30..32")
    tm.add_argument("--a23-capsule-train-reps", type=str, default="none")
    tm.add_argument("--a23-capsule-val-reps", type=str, default="938..1000")
    tm.add_argument("--sampled-field-dir", type=Path, default=None)
    tm.add_argument("--sampled-capsule-dir", type=Path, default=None)
    tm.add_argument("--eval-field-dir", type=Path, default=None)
    tm.add_argument("--eval-capsule-dir", type=Path, default=None)
    tm.add_argument("--expected-model-sha", type=str, required=True)
    tm.add_argument("--vsearch-alpha", type=float, default=0.0)
    tm.add_argument("--model", choices=["linear", "mlp"], default="mlp")
    tm.add_argument("--encoder", choices=["printed_pt", "computed_pt", "basic_e3"], default="basic_e3")
    tm.add_argument("--hidden", type=int, default=256)
    tm.add_argument("--dropout", type=float, default=0.2)
    tm.add_argument("--seed", type=int, default=0)
    tm.add_argument("--batch-size", type=int, default=1024)
    tm.add_argument("--lr", type=float, default=1e-3)
    tm.add_argument("--weight-decay", type=float, default=1e-4)
    tm.add_argument("--patience", type=int, default=5)
    tm.add_argument("--min-delta", type=float, default=1e-4)
    tm.add_argument("--max-epochs", type=int, default=50)
    tm.add_argument("--min-steps", type=int, default=500)
    tm.add_argument("--device", default="cpu")
    tm.add_argument("--out", type=Path, required=True)

    em = sub.add_parser("eval-model")
    em.add_argument("--model-path", type=Path, required=True)
    em.add_argument("--onpolicy-field-dir", type=Path, default=None)
    em.add_argument("--onpolicy-capsule-dir", type=Path, default=None)
    em.add_argument("--onpolicy-field-val-reps", type=str, default="6..8,14..16")
    em.add_argument("--onpolicy-capsule-val-reps", type=str, default="200..250,450..500")
    em.add_argument("--a23-field-dir", type=Path, default=None)
    em.add_argument("--a23-capsule-dir", type=Path, default=None)
    em.add_argument("--extra-a23-field-dir", type=Path, default=None)
    em.add_argument("--extra-a23-capsule-dir", type=Path, default=None)
    em.add_argument("--a23-field-val-reps", type=str, default="30..32")
    em.add_argument("--a23-capsule-val-reps", type=str, default="938..1000")
    em.add_argument("--sampled-field-dir", type=Path, default=None)
    em.add_argument("--sampled-capsule-dir", type=Path, default=None)
    em.add_argument("--expected-model-sha", type=str, default=None)

    args = ap.parse_args()
    if args.cmd == "smoke":
        cmd_smoke()
    elif args.cmd == "parity-fixture":
        cmd_parity_fixture(args.out, args.hidden, args.n, args.seed)
    elif args.cmd == "label-optimism":
        cmd_label_optimism(args.field_dir, args.max_rep)
    elif args.cmd == "feature-stats":
        print(json.dumps(
            compute_feature_stats(
                args.field_dir,
                capsule_dir=args.capsule_dir,
                field_max_rep=args.field_max_rep,
                capsule_max_rep=args.capsule_max_rep,
                subset_sizes=args.sizes,
                expected_encoder=args.encoder,
                extra_field_dir=args.extra_field_dir,
                extra_capsule_dir=args.extra_capsule_dir,
            ),
            indent=2,
        ))
    elif args.cmd == "diff-exports":
        print(json.dumps(
            verify_computed_pt_export_diff(
                args.printed_dir,
                args.computed_dir,
                expected_set=args.expected_set,
                expected_base=args.expected_base,
            ),
            indent=2,
        ))
    elif args.cmd == "verify-e3-alignment":
        print(json.dumps(
            verify_e3_export_alignment(
                args.computed_dir,
                args.e3_dir,
                expected_set=args.expected_set,
                expected_base=args.expected_base,
                extra_dir=args.extra_dir,
                prefix_only=args.prefix_only,
            ),
            indent=2,
        ))
    elif args.cmd == "train-mix":
        cmd_train_mix(args)
    elif args.cmd == "eval-model":
        cmd_eval_model(args)
    else:
        cmd_train(args)


if __name__ == "__main__":
    main()
