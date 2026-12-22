#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""a2_3_h2h_power.py — planning power model for A2.3's step-3 head-to-head.

    uv run --no-project --with numpy python -I arcana-ai/scripts/a2_3_h2h_power.py check
    uv run --no-project --with numpy python -I arcana-ai/scripts/a2_3_h2h_power.py power

A planning model, not a measurement: its figures estimate the power of A2.3's
64-deck paired head-to-head (2,016 blocks, 4 games per block, deck-jackknife
95% lower bound > 0.5) calibrated to A2.2 arm X's empirical block matrix
(`docs/a2-field/results/X.csv`).

Why a separate script from `a2_field_power.py`: `a2_field_power.py` models
A2.2's E2 ranking test (Spearman's rho via deck bootstrap). Step 3 of A2.3 is
a paired head-to-head point-rate evaluated by the delete-one-deck jackknife
(`a2_field_summary.py::head_to_head`).

The model. For an n = 64 deck field (M = n(n-1)/2 = 2,016 unordered pairs),
each pair (i, j) has a block mean b_ij in [0, 1] (pilot A's average points over
4 games in BLOCK_GAMES order):

    b_ij = clip(mu + u_i + u_j + e_ij, 0, 1)

where u_k ~ N(0, sigma_deck^2) is deck k's shared effect across the (n-1)
blocks that include deck k, and e_ij ~ N(0, sigma_block^2 / blocks_per_pair)
is the pair-block residual (matchup interaction + 4-game outcome noise).
Notice that increasing `blocks_per_pair` shrinks e_ij but cannot shrink u_k
(deck heterogeneity across the 64-deck field).

Calibration from X.csv (ANOVA / method of moments on the symmetric pair matrix):
Let m_k be the mean of the (n-1) blocks containing deck k, and s the grand mean.
Under b_ij = mu + u_i + u_j + e_ij:
  - True variance of grand mean: Var(s) = (4/n) * sigma_deck^2 + (1/M) * sigma_block^2
  - Total block variance:        Var(b_ij) = 2 * sigma_deck^2 + sigma_block^2
  - Delete-one-deck jackknife:   E[SE_jack^2] = (4/n) * sigma_deck^2 + (4/(n(n-2))) * sigma_block^2
                                              ≈ (4/n) * sigma_deck^2 + (2/M) * sigma_block^2
    Because deleting deck i and deleting deck j each drop the same pair residual
    e_ij, the order-2 U-statistic jackknife counts pairwise block variance twice
    (Efron-Stein upward bias), making the jackknife SE strictly conservative.
    We solve the exact finite-n ANOVA system for (sigma_deck^2, sigma_block^2)
    from V_tot and V_row, then simulate the actual delete-one-deck jackknife.

Because a learned leaf vs vmc-material may have less or more deck-to-deck
heterogeneity than vmc-material vs PIMC 32/320, `power` reports 0.5x, 1.0x and
1.5x X's sigma_deck for both 1 and 2 blocks/pair, plus a higher within-block
noise check (sigma_block = 0.25).
"""

import argparse
import csv
import math
from pathlib import Path

import numpy as np

DEFAULT_X_CSV = Path(__file__).resolve().parents[2] / "docs" / "a2-field" / "results" / "X.csv"
Z_975 = 1.96


def load_x_blocks(path: Path) -> tuple[int, np.ndarray]:
    """Return (n_decks, M) where M is an (n, n) symmetric matrix of block means
    in [0, 1] with NaN on the diagonal."""
    decks = 0
    rows = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            if line.startswith("deck,"):
                decks += 1
            elif line.startswith("block,"):
                parts = line.split(",")
                i, j = int(parts[1]), int(parts[2])
                g = [float(x) for x in parts[4:8]]
                rows.append((i, j, sum(g) / 4.0))
    mat = np.full((decks, decks), np.nan, dtype=np.float64)
    for i, j, mean in rows:
        mat[i, j] = mean
        mat[j, i] = mean
    return decks, mat


def jackknife_stats_matrix(mat: np.ndarray) -> dict[str, float]:
    """Compute grand mean, fixed-field block SE, and delete-one-deck jackknife
    SE on a single (n, n) symmetric matrix of block means (NaN diagonal).
    Matches `a2_field_summary.py::head_to_head`."""
    n = mat.shape[0]
    iu = np.triu_indices(n, k=1)
    vals = mat[iu]
    blocks = len(vals)
    total = float(vals.sum())
    s = total / blocks
    block_se = float(vals.std(ddof=1) / math.sqrt(blocks))

    # Deleting deck k removes all (n-1) entries in row k (excluding diagonal).
    row_sums = np.nansum(mat, axis=1)
    kept_blocks = blocks - (n - 1)
    loo = (total - row_sums) / kept_blocks
    mean_loo = float(loo.mean())
    jack_se = math.sqrt((n - 1) / n * float(np.sum((loo - mean_loo) ** 2)))
    return {
        "n": n,
        "blocks": blocks,
        "s": s,
        "block_se": block_se,
        "block_lo": s - Z_975 * block_se,
        "block_hi": s + Z_975 * block_se,
        "jack_se": jack_se,
        "jack_lo": s - Z_975 * jack_se,
        "jack_hi": s + Z_975 * jack_se,
        "block_sd": float(vals.std(ddof=1)),
    }


def calibrate_from_x(mat: np.ndarray) -> dict[str, float]:
    """Solve the finite-n method-of-moments equations for (sigma_deck, sigma_block)
    from an observed symmetric pair matrix."""
    n = mat.shape[0]
    iu = np.triu_indices(n, k=1)
    vals = mat[iu]
    s = float(vals.mean())
    m = len(vals)

    # Row-mean variance (centered): m_k - s = ((n-2)/(n-1)) (u_k - u_bar) + row_e_k
    # Exact finite-n expectations for sample variance across blocks V_tot and
    # sample variance across deck means V_row = (1/(n-1)) sum_k (m_k - s)^2:
    #   E[V_row] = ((n - 2) / (n - 1))^2 * sigma_deck^2 + (n - 2) / ((n - 1)^2) * sigma_block^2
    #   E[V_tot] = (2 * (m - 1) - 2 * (n - 2)) / ... -> simpler: compute directly from
    #   E[sum_{i<j} (b_ij - s)^2 / (m - 1)]:
    #     sum (u_i + u_j - 2 u_bar)^2 has expectation (n - 1) * (n - 2) * sigma_deck^2
    #     Wait: sum_{i<j} (u_i + u_j - 2 u_bar)^2 = (n - 2) * sum_k (u_k - u_bar)^2
    #     and E[sum_k (u_k - u_bar)^2] = (n - 1) * sigma_deck^2.
    #     So E[V_tot] = ((n - 1) * (n - 2) / (m - 1)) * sigma_deck^2 + sigma_block^2.
    # Let's double check V_row:
    #   m_k - s = (1/(n-1)) * ((n-2) (u_k - u_bar) + sum_{j!=k} e_kj - (2/n) sum_{a<b} e_ab)
    #   Actually E[sum_k (row_sum_e_k - (2/n) sum_all e)^2]:
    #     sum_k (row_sum_e_k)^2 has expectation 2 * m * sigma_block^2 = n(n-1) * sigma_block^2
    #     (4/n) * (sum_all e)^2 has expectation (4/n) * m * sigma_block^2 = 2(n-1) * sigma_block^2
    #     Difference = (n - 2)(n - 1) * sigma_block^2.
    #   Dividing by (n - 1)^2 for (m_k - s)^2 and by (n - 1) for sample variance:
    #     E[V_row] = ((n - 2)/(n - 1))^2 * sigma_deck^2 + ((n - 2)/(n - 1)^2) * sigma_block^2.
    row_means = np.nanmean(mat, axis=1)
    v_tot = float(vals.var(ddof=1))
    v_row = float(row_means.var(ddof=1))

    a11 = (n - 1) * (n - 2) / (m - 1)
    a12 = 1.0
    a21 = ((n - 2) / (n - 1)) ** 2
    a22 = (n - 2) / ((n - 1) ** 2)

    det = a11 * a22 - a12 * a21
    var_deck = max(0.0, (v_tot * a22 - v_row * a12) / det)
    var_block = max(0.0, (a11 * v_row - a21 * v_tot) / det)

    stats = jackknife_stats_matrix(mat)
    stats["sigma_deck"] = math.sqrt(var_deck)
    stats["sigma_block"] = math.sqrt(var_block)
    return stats


def simulate_power(
    n_decks: int,
    edges: list[float],
    sigma_deck: float,
    sigma_block: float,
    blocks_per_pair: int,
    reps: int,
    seed: int,
) -> list[dict[str, float]]:
    """Vectorized Monte Carlo of the delete-one-deck jackknife lower bound > 0.5."""
    rng = np.random.default_rng(seed)
    iu = np.triu_indices(n_decks, k=1)
    m = len(iu[0])
    kept = m - (n_decks - 1)
    eff_block_sd = sigma_block / math.sqrt(blocks_per_pair)

    results = []
    # Process in chunks to keep memory small.
    chunk = min(reps, 500)
    for edge in edges:
        mu = 0.5 + edge
        hits = 0
        se_sum = 0.0
        lo_sum = 0.0
        s_all = np.empty(reps, dtype=np.float64)
        done = 0
        while done < reps:
            b = min(chunk, reps - done)
            u = rng.normal(0.0, sigma_deck, size=(b, n_decks))
            e = rng.normal(0.0, eff_block_sd, size=(b, m))
            vals = np.clip(mu + u[:, iu[0]] + u[:, iu[1]] + e, 0.0, 1.0)

            # Build symmetric matrices to sum rows cleanly.
            mat = np.zeros((b, n_decks, n_decks), dtype=np.float64)
            mat[:, iu[0], iu[1]] = vals
            mat[:, iu[1], iu[0]] = vals

            total = vals.sum(axis=1)  # (b,)
            s = total / m
            s_all[done:done + b] = s
            row_sums = mat.sum(axis=2)  # (b, n_decks)
            loo = (total[:, None] - row_sums) / kept
            mean_loo = loo.mean(axis=1, keepdims=True)
            jack_se = np.sqrt(((n_decks - 1) / n_decks) * np.sum((loo - mean_loo) ** 2, axis=1))
            jack_lo = s - Z_975 * jack_se

            hits += int(np.sum(jack_lo > 0.5))
            se_sum += float(jack_se.sum())
            lo_sum += float(jack_lo.sum())
            done += b

        results.append({
            "edge": edge,
            "mu": mu,
            "power": hits / reps,
            "mean_se": se_sum / reps,
            "true_sd": float(s_all.std(ddof=1)),
            "mean_lo": lo_sum / reps,
        })
    return results


def cmd_check(x_csv: Path) -> None:
    n, mat = load_x_blocks(x_csv)
    assert n == 64, f"expected 64 decks, got {n}"
    cal = calibrate_from_x(mat)
    # Match A2.2's published arm X figures (docs/a2-field/results/README.md):
    # s_X = 4415/8064 = 0.547495..., jackknife [0.533, 0.562], block [0.538, 0.557].
    assert abs(cal["s"] - 4415 / 8064) < 1e-12, f"s mismatch: {cal['s']}"
    assert abs(cal["jack_lo"] - 0.533) < 0.001, f"jack_lo mismatch: {cal['jack_lo']}"
    assert abs(cal["jack_hi"] - 0.562) < 0.001, f"jack_hi mismatch: {cal['jack_hi']}"
    assert abs(cal["block_lo"] - 0.538) < 0.001, f"block_lo mismatch: {cal['block_lo']}"
    assert abs(cal["block_hi"] - 0.557) < 0.001, f"block_hi mismatch: {cal['block_hi']}"

    # Verify calibration reproduces empirical SE_jack. Because the delete-one-deck
    # jackknife on an order-2 U-statistic counts pairwise residuals twice
    # (Efron-Stein upward bias), mean_se > true_sd and null alpha < 0.025 (conservative).
    null = simulate_power(
        n_decks=64,
        edges=[0.0],
        sigma_deck=cal["sigma_deck"],
        sigma_block=cal["sigma_block"],
        blocks_per_pair=1,
        reps=4000,
        seed=20261208,
    )[0]
    assert abs(null["mean_se"] - cal["jack_se"]) < 0.0005, (
        f"simulated SE {null['mean_se']:.5f} vs empirical {cal['jack_se']:.5f}"
    )
    assert null["mean_se"] > null["true_sd"], "order-2 U-stat jackknife must be conservative"
    expected_alpha = 0.5 * math.erfc((Z_975 * null["mean_se"] / null["true_sd"]) / math.sqrt(2.0))
    assert abs(null["power"] - expected_alpha) < 0.005, (
        f"null alpha {null['power']:.4f} vs theoretical {expected_alpha:.4f}"
    )
    print(
        f"check: OK (X.csv s={cal['s']:.6f}, jack_se={cal['jack_se']:.5f}, "
        f"sim_se={null['mean_se']:.5f}, true_sd={null['true_sd']:.5f}, "
        f"null_alpha={null['power']:.4f}, theory={expected_alpha:.4f})"
    )


def cmd_power(x_csv: Path, reps: int, seed: int) -> None:
    n, mat = load_x_blocks(x_csv)
    cal = calibrate_from_x(mat)
    print(f"# Calibration from {x_csv.name} (n={n} decks, {int(cal['blocks'])} blocks)")
    print(
        f"# s_X = {cal['s']:.4f}  jack_SE = {cal['jack_se']:.5f} [{cal['jack_lo']:.3f}, {cal['jack_hi']:.3f}]  "
        f"block_SE = {cal['block_se']:.5f} [{cal['block_lo']:.3f}, {cal['block_hi']:.3f}]"
    )
    print(
        f"# ANOVA decomposition: sigma_deck = {cal['sigma_deck']:.5f}, "
        f"sigma_block = {cal['sigma_block']:.5f} (block_sd = {cal['block_sd']:.5f})"
    )
    print(f"# Monte Carlo: reps={reps}, seed={seed}, rule: jack_lo > 0.5 (95% two-sided CI, z={Z_975})")

    edges = [0.000, 0.010, 0.015, 0.020, 0.025, 0.030, 0.040]
    configs = [
        ("1 blk/pair (8,064 g), 1.0x deck_sd (X)", 1, 1.0, cal["sigma_block"]),
        ("2 blk/pair (16,128 g), 0.5x deck_sd", 2, 0.5, cal["sigma_block"]),
        ("2 blk/pair (16,128 g), 1.0x deck_sd (X)", 2, 1.0, cal["sigma_block"]),
        ("2 blk/pair (16,128 g), 1.5x deck_sd", 2, 1.5, cal["sigma_block"]),
        ("2 blk/pair (16,128 g), 1.0x deck_sd, sigma_block=0.25", 2, 1.0, 0.25),
    ]
    for idx, (label, bpp, scale, sb) in enumerate(configs):
        sd_d = cal["sigma_deck"] * scale
        rows = simulate_power(n, edges, sd_d, sb, bpp, reps, seed + idx * 101)
        print(f"\n## {label} (sigma_deck={sd_d:.4f}, sigma_block={sb:.4f})")
        print("true_rate   edge   true_SD  mean_SE  mean_lo  P(lo>0.5)")
        for r in rows:
            print(
                f"  {r['mu']:6.3f}  +{r['edge']:5.3f}   {r['true_sd']:7.5f}  {r['mean_se']:7.5f}   {r['mean_lo']:6.4f}    {r['power']:6.3f}"
            )


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--x-csv", type=Path, default=DEFAULT_X_CSV)
    sub = ap.add_subparsers(dest="mode", required=True)
    sub.add_parser("check")
    p = sub.add_parser("power")
    p.add_argument("--reps", type=int, default=4000)
    p.add_argument("--seed", type=int, default=20261208)
    args = ap.parse_args()
    if args.mode == "check":
        cmd_check(args.x_csv)
    else:
        cmd_power(args.x_csv, args.reps, args.seed)


if __name__ == "__main__":
    main()
