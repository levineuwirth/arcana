#!/usr/bin/env python3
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
import copy
import csv
import json
import math
import struct
import tempfile
from pathlib import Path

import numpy as np
import torch
import torch.nn as nn

DIM = 123
STD_FLOOR = 0.05  # natural floor for BasicE2Encoder features in [-1, 1]
AWGT_MAGIC = b"AWGT"
AWGT_VERSION = 1
AWGT_KIND_LINEAR = 1
AWGT_KIND_MLP = 2
ACT_NONE = 0
ACT_TANH = 1
ACT_RELU = 2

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
) -> None:
    means = np.asarray(means, dtype="<f4").reshape(DIM)
    stds = np.asarray(stds, dtype="<f4").reshape(DIM)
    weights = np.asarray(weights, dtype="<f4").reshape(DIM)
    bias_arr = np.asarray([bias], dtype="<f4")
    header = struct.pack("<4sIIIII", AWGT_MAGIC, AWGT_VERSION, AWGT_KIND_LINEAR, ACT_NONE, DIM, 0)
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
) -> None:
    w1 = np.asarray(w1, dtype="<f4")
    h, d = w1.shape
    assert d == DIM, f"expected input dim {DIM}, got {d}"
    means = np.asarray(means, dtype="<f4").reshape(DIM)
    stds = np.asarray(stds, dtype="<f4").reshape(DIM)
    b1 = np.asarray(b1, dtype="<f4").reshape(h)
    w2 = np.asarray(w2, dtype="<f4").reshape(h)
    b2_arr = np.asarray([b2], dtype="<f4")
    header = struct.pack("<4sIIIII", AWGT_MAGIC, AWGT_VERSION, AWGT_KIND_MLP, activation, DIM, h)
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
        self.fc = nn.Linear(d, 1)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.fc(x).squeeze(-1)


class ReluMlpLeaf(nn.Module):
    def __init__(self, d: int = DIM, hidden: int = 128):
        super().__init__()
        self.fc1 = nn.Linear(d, hidden)
        self.act = nn.ReLU()
        self.fc2 = nn.Linear(hidden, 1)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.fc2(self.act(self.fc1(x))).squeeze(-1)


# ---------------------------------------------------------------------------
# Exported corpus memmap reader
# ---------------------------------------------------------------------------

class ExportedSplit:
    """Memory-mapped view over a directory produced by `corpus_export.rs`."""

    def __init__(self, directory: Path):
        self.dir = directory
        self.games: list[dict] = []
        with open(directory / "games.tsv", encoding="utf-8") as f:
            for row in csv.DictReader(f, delimiter="\t"):
                self.games.append({
                    "game_idx": int(row["game_idx"]),
                    "key": row["key"],
                    "set": row["set"],
                    "pair_or_deck": int(row["pair_or_deck"]),
                    "rep": int(row["rep"]),
                    "n_rows": int(row["n_rows"]),
                })
        n_rows = sum(g["n_rows"] for g in self.games)
        self.X = np.memmap(directory / "X.f32", dtype="<f4", mode="r", shape=(n_rows, DIM))
        self.y = np.memmap(directory / "y.f32", dtype="<f4", mode="r", shape=(n_rows,))
        self.game_idx = np.memmap(directory / "game_idx.u32", dtype="<u4", mode="r", shape=(n_rows,))
        self.n_rows = n_rows

    def rows_for_games(self, game_ids: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        mask = np.isin(self.game_idx, game_ids)
        return np.array(self.X[mask], dtype=np.float32), np.array(self.y[mask], dtype=np.float32)


def validate_export_meta(
    directory: Path,
    expected_set: str,
    expected_base: int,
    expected_pimc: str = "pimc 16/160/10",
    expected_stride: int = 4,
    expected_both_perspectives: bool = True,
) -> dict:
    """Verify `meta.json` written by `corpus_export.rs` so held-out or wrong-budget
    exports can never be passed silently as training data (or vice versa)."""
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
    return meta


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
) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, dict]:
    """Build nested training subset + fixed internal validation split by game."""
    if verify_meta:
        validate_export_meta(field_dir, expected_set="field", expected_base=20000)
        if capsule_dir is not None:
            validate_export_meta(capsule_dir, expected_set="capsule", expected_base=21000)

    rng = np.random.default_rng(SUBSET_ORDER_SEED)

    field = ExportedSplit(field_dir)
    f_active = _canonical_active_game_ids(field.games, field_active_max_rep)
    f_val = np.array([g["game_idx"] for g in field.games if g["rep"] > field_active_max_rep], dtype=np.uint32)
    if len(f_val) == 0:
        raise ValueError(f"no internal validation games found in {field_dir} with rep > {field_active_max_rep}")
    if n_field_games > len(f_active):
        raise ValueError(f"requested {n_field_games} field games, only {len(f_active)} active available")
    f_order = rng.permutation(f_active)
    f_train_ids = f_order[:n_field_games]

    xs_tr, ys_tr = [None], [None]
    x_ft, y_ft = field.rows_for_games(f_train_ids)
    x_fv, y_fv = field.rows_for_games(f_val)
    xs_tr = [x_ft]
    ys_tr = [y_ft]
    xs_va = [x_fv]
    ys_va = [y_fv]
    n_cap_train = 0
    n_cap_val = 0

    if capsule_dir is not None:
        cap = ExportedSplit(capsule_dir)
        c_active = _canonical_active_game_ids(cap.games, capsule_active_max_rep)
        c_val = np.array([g["game_idx"] for g in cap.games if g["rep"] > capsule_active_max_rep], dtype=np.uint32)
        n_cap_train = min(len(c_active), round(n_field_games * len(c_active) / max(1, len(f_active))))
        c_order = rng.permutation(c_active)
        c_train_ids = c_order[:n_cap_train]
        x_ct, y_ct = cap.rows_for_games(c_train_ids)
        xs_tr.append(x_ct)
        ys_tr.append(y_ct)
        if len(c_val) > 0:
            x_cv, y_cv = cap.rows_for_games(c_val)
            xs_va.append(x_cv)
            ys_va.append(y_cv)
            n_cap_val = len(c_val)

    x_train = np.concatenate(xs_tr, axis=0)
    y_train = np.concatenate(ys_tr, axis=0)
    x_val = np.concatenate(xs_va, axis=0)
    y_val = np.concatenate(ys_va, axis=0)
    info = {
        "n_field_train_games": int(len(f_train_ids)),
        "n_field_val_games": int(len(f_val)),
        "n_capsule_train_games": int(n_cap_train),
        "n_capsule_val_games": int(n_cap_val),
        "n_train_rows": int(len(y_train)),
        "n_val_rows": int(len(y_val)),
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
    patience: int = 5,
    min_delta: float = 1e-4,
    max_epochs: int = 50,
    min_steps: int = 500,
    device_str: str = "cpu",
) -> tuple[nn.Module, np.ndarray, np.ndarray, dict]:
    torch.manual_seed(seed)
    np_rng = np.random.default_rng(seed)
    device = torch.device(device_str)

    means, stds = fit_standardizer(x_train)
    # Standardize training array once in float32.
    x_tr_std = ((x_train - means) / stds).astype(np.float32, copy=False)

    if model_kind == "linear":
        model: nn.Module = LinearLeaf(DIM).to(device)
    elif model_kind == "mlp":
        model = ReluMlpLeaf(DIM, hidden=hidden).to(device)
    else:
        raise ValueError(f"unknown model kind {model_kind}")

    opt = torch.optim.AdamW(model.parameters(), lr=lr, weight_decay=weight_decay)
    loss_fn = nn.BCEWithLogitsLoss()

    n = len(y_train)
    best_val = math.inf
    best_state = copy.deepcopy(model.state_dict())
    best_epoch = 0
    bad_epochs = 0
    total_steps = 0
    last_train_ce = math.nan

    for epoch in range(1, max_epochs + 1):
        model.train()
        perm = np_rng.permutation(n)
        epoch_loss_sum = 0.0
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

        last_train_ce = epoch_loss_sum / max(1, n)
        val_ce = eval_bce(model, x_val, y_val, means, stds, device=device)

        if val_ce < best_val - min_delta:
            best_val = val_ce
            best_state = copy.deepcopy(model.state_dict())
            best_epoch = epoch
            bad_epochs = 0
        else:
            if val_ce < best_val:
                best_val = val_ce
                best_state = copy.deepcopy(model.state_dict())
                best_epoch = epoch
            if total_steps >= min_steps:
                bad_epochs += 1

        if total_steps >= min_steps and bad_epochs >= patience:
            break

    model.load_state_dict(best_state)
    model.cpu().eval()
    metrics = {
        "model": model_kind,
        "hidden": hidden if model_kind == "mlp" else 0,
        "seed": seed,
        "best_epoch": best_epoch,
        "epochs_run": epoch,
        "total_steps": total_steps,
        "last_train_ce": last_train_ce,
        "best_val_ce": best_val,
        "n_params": sum(p.numel() for p in model.parameters()),
    }
    return model, means, stds, metrics


def export_model(model: nn.Module, means: np.ndarray, stds: np.ndarray, out_path: Path) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(model, LinearLeaf):
        w = model.fc.weight.detach().cpu().numpy().reshape(DIM)
        b = float(model.fc.bias.detach().cpu().item())
        save_awgt_linear(out_path, means, stds, w, b)
    elif isinstance(model, ReluMlpLeaf):
        w1 = model.fc1.weight.detach().cpu().numpy()  # (H, 123) row-major
        b1 = model.fc1.bias.detach().cpu().numpy()
        w2 = model.fc2.weight.detach().cpu().numpy().reshape(-1)
        b2 = float(model.fc2.bias.detach().cpu().item())
        save_awgt_mlp(out_path, means, stds, w1, b1, w2, b2, activation=ACT_RELU)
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

    export_model(mlp, means, stds, out_dir / "mlp.awgt")
    export_model(lin, means, stds, out_dir / "linear.awgt")

    x_std = torch.from_numpy(((inputs - means) / stds).astype(np.float32))
    with torch.no_grad():
        exp_mlp = torch.sigmoid(mlp(x_std)).numpy().astype("<f4")
        exp_lin = torch.sigmoid(lin(x_std)).numpy().astype("<f4")

    inputs.astype("<f4").tofile(out_dir / "inputs.f32")
    exp_mlp.tofile(out_dir / "expected_mlp.f32")
    exp_lin.tofile(out_dir / "expected_linear.f32")
    print(f"wrote parity fixture to {out_dir} (n={n_inputs}, hidden={hidden})")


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
        export_model(lin_m, lin_means, lin_stds, p / "lin.awgt")
        export_model(mlp_m, mlp_means, mlp_stds, p / "mlp.awgt")
        assert (p / "mlp.awgt").stat().st_size == 24 + 4 * (2 * DIM + 128 * DIM + 256 + 1)
        assert (p / "lin.awgt").stat().st_size == 24 + 4 * (3 * DIM + 1)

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
    print(json.dumps({"smoke": "OK", "linear": lin_met, "mlp": mlp_met}, indent=2))


def cmd_train(args: argparse.Namespace) -> None:
    x_tr, y_tr, x_va, y_va, split_info = select_train_and_val(
        args.field_dir,
        args.capsule_dir,
        args.n_field_games,
        field_active_max_rep=args.field_active_max_rep,
        capsule_active_max_rep=args.capsule_active_max_rep,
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
        patience=args.patience,
        min_delta=args.min_delta,
        max_epochs=args.max_epochs,
        min_steps=args.min_steps,
        device_str=args.device,
    )
    export_model(model, means, stds, args.out)
    out = {**split_info, **metrics, "out": str(args.out)}
    ef_m = ec_m = None
    if args.eval_field_dir is not None:
        validate_export_meta(args.eval_field_dir, expected_set="field", expected_base=22000)
        ef = ExportedSplit(args.eval_field_dir)
        ef_m = eval_metrics(model, np.array(ef.X), np.array(ef.y), means, stds)
        out["heldout_field"] = ef_m
    if args.eval_capsule_dir is not None:
        validate_export_meta(args.eval_capsule_dir, expected_set="capsule", expected_base=23000)
        ec = ExportedSplit(args.eval_capsule_dir)
        ec_m = eval_metrics(model, np.array(ec.X), np.array(ec.y), means, stds)
        out["heldout_capsule"] = ec_m
    if ef_m is not None and ec_m is not None:
        nf, nc = ef_m["n_rows"], ec_m["n_rows"]
        nt = nf + nc
        out["heldout_combined"] = {
            "ce": (ef_m["ce"] * nf + ec_m["ce"] * nc) / nt,
            "self_entropy": (ef_m["self_entropy"] * nf + ec_m["self_entropy"] * nc) / nt,
            "excess_ce": (ef_m["excess_ce"] * nf + ec_m["excess_ce"] * nc) / nt,
            "brier": (ef_m["brier"] * nf + ec_m["brier"] * nc) / nt,
            "n_rows": nt,
        }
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


def _open_feature_memmaps(directory: Path) -> tuple[list[dict], np.memmap, np.memmap]:
    """Open ONLY games.tsv, X.f32, and game_idx.u32 (never y.f32)."""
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
    x_mm = np.memmap(directory / "X.f32", dtype="<f4", mode="r", shape=(n_rows, DIM))
    g_mm = np.memmap(directory / "game_idx.u32", dtype="<u4", mode="r", shape=(n_rows,))
    return games, x_mm, g_mm


def _stream_column_stats(
    sources: list[tuple[np.memmap, np.memmap, np.ndarray]],
    chunk_rows: int = 262_144,
) -> tuple[int, np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """Streaming parallel-batch (Chan's algorithm) column min/max/mean/std in float64.
    Never materializes the full dataset in memory."""
    count = 0
    mean = np.zeros(DIM, dtype=np.float64)
    m2 = np.zeros(DIM, dtype=np.float64)
    mins = np.full(DIM, np.inf, dtype=np.float64)
    maxs = np.full(DIM, -np.inf, dtype=np.float64)

    for x_mm, g_mm, game_ids in sources:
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
            xb = np.asarray(x_mm[start:end][mask], dtype=np.float64)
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
) -> dict:
    """Label-free feature variance audit matching `select_train_and_val` +
    `fit_standardizer` (pooling active field + proportional active capsule games):
    opens ONLY meta.json, games.tsv, game_idx.u32, and X.f32 (never y.f32), and
    streams in chunks to avoid copying the full dataset into float64 RAM."""
    if verify_meta:
        validate_export_meta(field_dir, expected_set="field", expected_base=20000)
        if capsule_dir is not None:
            validate_export_meta(capsule_dir, expected_set="capsule", expected_base=21000)

    rng = np.random.default_rng(SUBSET_ORDER_SEED)
    f_games, f_x, f_g = _open_feature_memmaps(field_dir)
    f_active = _canonical_active_game_ids(f_games, field_max_rep)
    f_order = rng.permutation(f_active)

    c_x = c_g = c_order = None
    c_active_len = 0
    if capsule_dir is not None:
        c_games, c_x, c_g = _open_feature_memmaps(capsule_dir)
        c_active = _canonical_active_game_ids(c_games, capsule_max_rep)
        c_active_len = len(c_active)
        c_order = rng.permutation(c_active)

    if subset_sizes is None:
        subset_sizes = sorted({min(500, len(f_active)), len(f_active)})

    reports = []
    for k in subset_sizes:
        if k > len(f_active):
            continue
        sources: list[tuple[np.memmap, np.memmap, np.ndarray]] = [(f_x, f_g, f_order[:k])]
        n_cap = 0
        if c_order is not None and c_x is not None and c_g is not None:
            n_cap = min(c_active_len, round(k * c_active_len / max(1, len(f_active))))
            sources.append((c_x, c_g, c_order[:n_cap]))

        n_rows, mins, maxs, means, stds = _stream_column_stats(sources)
        below = [
            {
                "col": int(j),
                "min": float(mins[j]),
                "max": float(maxs[j]),
                "mean": float(means[j]),
                "std": float(stds[j]),
            }
            for j in range(DIM)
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
        "field_active_max_rep": field_max_rep,
        "capsule_active_max_rep": capsule_max_rep,
        "std_floor": std_floor,
        "subsets": reports,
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
    fs.add_argument("--field-max-rep", type=int, default=FIELD_ACTIVE_MAX_REP)
    fs.add_argument("--capsule-max-rep", type=int, default=CAPSULE_ACTIVE_MAX_REP)
    fs.add_argument("--sizes", type=int, nargs="*", default=None)

    tr = sub.add_parser("train")
    tr.add_argument("--field-dir", type=Path, required=True)
    tr.add_argument("--capsule-dir", type=Path, default=None)
    tr.add_argument("--eval-field-dir", type=Path, default=None)
    tr.add_argument("--eval-capsule-dir", type=Path, default=None)
    tr.add_argument("--model", choices=["linear", "mlp"], required=True)
    tr.add_argument("--hidden", type=int, default=128)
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
            ),
            indent=2,
        ))
    else:
        cmd_train(args)


if __name__ == "__main__":
    main()
