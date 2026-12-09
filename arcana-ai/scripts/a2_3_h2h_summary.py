#!/usr/bin/env python3
"""a2_3_h2h_summary.py — A2.3 step-3 paired head-to-head readout, fixed before the run.

    python3 -I arcana-ai/scripts/a2_3_h2h_summary.py --self-test
    python3 -I arcana-ai/scripts/a2_3_h2h_summary.py --manifest docs/a2-field/manifest-PI.csv \\
        [--check-only] [--blocks-per-pair 2] [--base-seed 24000] \\
        [--hidden 128] [--act relu] SHARD_FILE...

Reads the shard files emitted by `mlp::tests::a23_step3_h2h_shard`:
  - `config,a23_h2h,hidden=<h>,act=<act>,vmc=6/25/10,mode=sampled,blocks_per_pair=<B>,base_seed=<seed>,<k>/<K>`
  - `deck,<index>,<name>` (all 64 manifest decks in order)
  - `block,<i>,<j>,<d>,<g1>,<g2>,<g3>,<g4>,<seconds>` (vmc-learned's points in BLOCK_GAMES order)
  - `timing,<i>,<j>,<d>,<ln>,<lsum_us>,<lp50_us>,<lp95_us>,<mn>,<msum_us>,<mp50_us>,<mp95_us>` (optional)

Validation runs first and is complete before any outcome is printed. Any fault
prints structural diagnostics only (never a point) and exits 2. `--check-only`
prints `VALID` and exits 0.

Readout sums all `blocks_per_pair` blocks per unordered pair `(i, j)` before
computing the exact rational point-rate and the delete-one-deck jackknife 95%
interval (matching `a2_field_summary.py::head_to_head` generalized to B >= 1
blocks per pair). DECISIONS prints JSON with `adopt` (`s > 1/2` and
`jack_lo > 0.5`) and `verdict` (`"adopt"`, `"material_stands"` when
`jack_hi < 0.5`, else `"unresolved"`).
"""

import argparse
import csv
import fractions
import json
import math
import statistics
import sys
import tempfile
from pathlib import Path

F = fractions.Fraction
POINTS = {"0": 0, "0.5": 1, "1": 2}  # as half-points
Z_975 = 1.96


def pairs_of(n: int) -> list[tuple[int, int]]:
    return [(i, j) for i in range(n) for j in range(i + 1, n)]


def read_manifest(path: Path) -> list[tuple[int, str]]:
    with open(path, encoding="utf-8") as f:
        return [(int(r["index"]), r["name"]) for r in csv.DictReader(f)]


def expected_config_prefix(hidden: int, act: str, blocks_per_pair: int, base_seed: int) -> str:
    return (
        f"config,a23_h2h,hidden={hidden},act={act},vmc=6/25/10,mode=sampled,"
        f"blocks_per_pair={blocks_per_pair},base_seed={base_seed},"
    )


def check_shards(
    paths: list[Path],
    manifest: list[tuple[int, str]],
    hidden: int,
    act: str,
    blocks_per_pair: int,
    base_seed: int,
) -> tuple[list[tuple[int, int, int, tuple[int, int, int, int], float]], list[tuple], list[str]]:
    n = len(manifest)
    pair_index = {p: k for k, p in enumerate(pairs_of(n))}
    prefix = expected_config_prefix(hidden, act, blocks_per_pair, base_seed)
    rows = []
    timings = []
    faults = []
    seen: dict[tuple[int, int, int], int] = {}

    for path in paths:
        configs = 0
        decks: list[tuple[int, str]] = []
        shard: tuple[int, int] | None = None
        body_blocks = []
        body_timings = []
        with open(path, encoding="utf-8") as f:
            for lineno, line in enumerate(f, 1):
                where = f"{path}:{lineno}"
                line = line.rstrip("\n")
                if not line.strip():
                    continue
                if line.startswith("config,"):
                    configs += 1
                    if not line.startswith(prefix):
                        faults.append(f"{where}: config row does not match registered prefix")
                        continue
                    try:
                        k, K = (int(x) for x in line[len(prefix):].split("/"))
                        if not (0 <= k < K):
                            raise ValueError
                    except ValueError:
                        faults.append(f"{where}: malformed shard field")
                        continue
                    shard = (k, K)
                elif line.startswith("deck,"):
                    parts = line.split(",", 2)
                    try:
                        decks.append((int(parts[1]), parts[2]))
                    except (ValueError, IndexError):
                        faults.append(f"{where}: malformed deck row")
                elif line.startswith("block,"):
                    body_blocks.append((where, line.split(",")))
                elif line.startswith("timing,"):
                    body_timings.append((where, line.split(",")))
                else:
                    faults.append(f"{where}: unrecognized line")

        if configs != 1:
            faults.append(f"{path}: {configs} config rows, expected 1")
        if decks != manifest:
            faults.append(f"{path}: deck rows do not match manifest by index and name")

        for where, parts in body_blocks:
            if len(parts) != 9:
                faults.append(f"{where}: malformed block row ({len(parts)} fields)")
                continue
            try:
                i, j, d = int(parts[1]), int(parts[2]), int(parts[3])
            except ValueError:
                faults.append(f"{where}: pair or block index is not an integer")
                continue
            if not (0 <= i < j < n):
                faults.append(f"{where}: pair ({i}, {j}) outside manifest")
                continue
            if not (0 <= d < blocks_per_pair):
                faults.append(f"{where}: block index {d} outside 0..{blocks_per_pair}")
                continue
            if any(x not in POINTS for x in parts[4:8]):
                faults.append(f"{where}: pair ({i}, {j}) d={d}: points not in 0, 0.5, 1")
                continue
            hp = tuple(POINTS[x] for x in parts[4:8])
            try:
                secs = float(parts[8])
                if not math.isfinite(secs) or secs < 0.0:
                    raise ValueError
            except ValueError:
                faults.append(f"{where}: pair ({i}, {j}) d={d}: bad seconds")
                continue
            if shard is not None and pair_index[(i, j)] % shard[1] != shard[0]:
                faults.append(f"{where}: pair ({i}, {j}) not in shard {shard[0]}/{shard[1]}")
                continue
            seen[(i, j, d)] = seen.get((i, j, d), 0) + 1
            rows.append((i, j, d, hp, secs))

        for where, parts in body_timings:
            if len(parts) != 12:
                faults.append(f"{where}: malformed timing row ({len(parts)} fields)")
                continue
            try:
                vals = [int(x) for x in parts[1:]]
                if any(v < 0 for v in vals):
                    raise ValueError
            except ValueError:
                faults.append(f"{where}: non-integer or negative timing field")
                continue
            timings.append(tuple(vals))

    wanted = [(i, j, d) for (i, j) in pairs_of(n) for d in range(blocks_per_pair)]
    dup = [key for key, c in sorted(seen.items()) if c > 1]
    if dup:
        faults.append(f"{len(dup)} (pair, block) entries duplicated, first {dup[0]}")
    missing = [key for key in wanted if key not in seen]
    if missing:
        faults.append(f"{len(missing)} of {len(wanted)} (pair, block) entries missing, first {missing[0]}")
    if not rows:
        faults.append("no block rows")
    return rows, timings, faults


def head_to_head_by_pair(
    rows: list[tuple[int, int, int, tuple[int, int, int, int], float]],
    n: int,
    blocks_per_pair: int,
) -> dict:
    """Sum half-points across all `blocks_per_pair` blocks per pair `(i, j)`,
    then compute exact point-rate, delete-one-deck jackknife 95% CI, and
    fixed-field pair-mean 95% CI."""
    pair_hp: dict[tuple[int, int], int] = {}
    for i, j, _d, g, _secs in rows:
        pair_hp[(i, j)] = pair_hp.get((i, j), 0) + sum(g)
    n_pairs = len(pair_hp)
    hp_per_pair = 8 * blocks_per_pair  # 4 games/block * 2 half-points/game * B blocks
    total_hp = sum(pair_hp.values())
    s = F(total_hp, hp_per_pair * n_pairs)

    pair_means = [v / hp_per_pair for v in pair_hp.values()]
    m = sum(pair_means) / n_pairs
    sd = math.sqrt(sum((v - m) ** 2 for v in pair_means) / (n_pairs - 1))
    pair_half = Z_975 * sd / math.sqrt(n_pairs)

    loo = []
    for k in range(n):
        kept = [v for (i, j), v in pair_hp.items() if k not in (i, j)]
        loo.append(F(sum(kept), hp_per_pair * len(kept)))
    mean_loo = sum(loo) / n
    jack_se = math.sqrt((n - 1) / n * sum(float(v - mean_loo) ** 2 for v in loo))
    jack_lo = float(s) - Z_975 * jack_se
    jack_hi = float(s) + Z_975 * jack_se

    adopt = (s > F(1, 2)) and (jack_lo > 0.5)
    if adopt:
        verdict = "adopt"
    elif jack_hi < 0.5:
        verdict = "material_stands"
    else:
        verdict = "unresolved"

    return {
        "s": s,
        "s_float": float(s),
        "pairs": n_pairs,
        "blocks_per_pair": blocks_per_pair,
        "blocks": n_pairs * blocks_per_pair,
        "games": 4 * n_pairs * blocks_per_pair,
        "jack_se": jack_se,
        "jackknife": (jack_lo, jack_hi),
        "pair_ci": (float(s) - pair_half, float(s) + pair_half),
        "adopt": adopt,
        "verdict": verdict,
    }


def summarize_timings(timings: list[tuple]) -> dict | None:
    if not timings:
        return None
    ln = sum(t[3] for t in timings)
    lsum = sum(t[4] for t in timings)
    lp50s = [t[5] / 1000.0 for t in timings if t[3] > 0]
    lp95s = [t[6] / 1000.0 for t in timings if t[3] > 0]
    mn = sum(t[7] for t in timings)
    msum = sum(t[8] for t in timings)
    mp50s = [t[9] / 1000.0 for t in timings if t[7] > 0]
    mp95s = [t[10] / 1000.0 for t in timings if t[7] > 0]
    l_mean = (lsum / ln / 1000.0) if ln > 0 else 0.0
    m_mean = (msum / mn / 1000.0) if mn > 0 else 0.0
    return {
        "learned_decisions": ln,
        "learned_mean_ms": l_mean,
        "learned_median_block_p50_ms": statistics.median(lp50s) if lp50s else 0.0,
        "learned_median_block_p95_ms": statistics.median(lp95s) if lp95s else 0.0,
        "material_decisions": mn,
        "material_mean_ms": m_mean,
        "material_median_block_p50_ms": statistics.median(mp50s) if mp50s else 0.0,
        "material_median_block_p95_ms": statistics.median(mp95s) if mp95s else 0.0,
        "mean_ratio": (l_mean / m_mean) if m_mean > 0 else 0.0,
    }


def cmd_self_test() -> None:
    repo = Path(__file__).resolve().parents[2]
    manifest = read_manifest(repo / "docs" / "a2-field" / "manifest-PI.csv")
    x_csv = repo / "docs" / "a2-field" / "results" / "X.csv"
    n = len(manifest)
    assert n == 64

    # 1. Exact reproduction of A2.2 arm X (blocks_per_pair = 1).
    x_rows = []
    with open(x_csv, encoding="utf-8") as f:
        for line in f:
            if line.startswith("block,"):
                p = line.strip().split(",")
                x_rows.append((int(p[1]), int(p[2]), int(p[3]), tuple(POINTS[v] for v in p[4:8]), float(p[8])))
    res1 = head_to_head_by_pair(x_rows, n, blocks_per_pair=1)
    assert res1["s"] == F(4415, 8064), f"s mismatch: {res1['s']}"
    assert abs(res1["jackknife"][0] - 0.533) < 0.001
    assert abs(res1["jackknife"][1] - 0.562) < 0.001
    assert abs(res1["pair_ci"][0] - 0.538) < 0.001
    assert abs(res1["pair_ci"][1] - 0.557) < 0.001
    assert res1["adopt"] is True and res1["verdict"] == "adopt"

    # 2. Multi-block pair summing: duplicating every block as d=0 and d=1 must
    # preserve exact s, jackknife CI, and pair CI.
    x_rows_2 = [(i, j, d, hp, secs) for (i, j, _d, hp, secs) in x_rows for d in (0, 1)]
    res2 = head_to_head_by_pair(x_rows_2, n, blocks_per_pair=2)
    assert res2["s"] == res1["s"]
    assert abs(res2["jackknife"][0] - res1["jackknife"][0]) < 1e-12
    assert abs(res2["jackknife"][1] - res1["jackknife"][1]) < 1e-12
    assert res2["games"] == 16128

    # 3. Full shard validation (2 shards, 2 blocks/pair) + fault rejection.
    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)
        p_idx = {p: k for k, p in enumerate(pairs_of(n))}
        shards = [td_path / "s0.csv", td_path / "s1.csv"]
        for k, sp in enumerate(shards):
            with open(sp, "w", encoding="utf-8") as f:
                f.write(expected_config_prefix(128, "relu", 2, 24000) + f"{k}/2\n")
                for idx, name in manifest:
                    f.write(f"deck,{idx},{name}\n")
                for i, j, d, hp, secs in x_rows_2:
                    if p_idx[(i, j)] % 2 == k:
                        pts = ",".join("1" if v == 2 else ("0.5" if v == 1 else "0") for v in hp)
                        f.write(f"block,{i},{j},{d},{pts},{secs:.3f}\n")
                        f.write(f"timing,{i},{j},{d},100,240000,1500,7000,100,200000,1400,6000\n")

        rows, timings, faults = check_shards(shards, manifest, 128, "relu", 2, 24000)
        assert not faults, f"unexpected faults: {faults[:5]}"
        assert len(rows) == 4032 and len(timings) == 4032
        tsum = summarize_timings(timings)
        assert abs(tsum["learned_mean_ms"] - 2.4) < 1e-9 and abs(tsum["mean_ratio"] - 1.2) < 1e-9

        # Wrong base seed must fail validation.
        _, _, bad_seed = check_shards(shards, manifest, 128, "relu", 2, 3000)
        assert bad_seed, "expected fault on wrong base_seed"

        # Missing shard must fail validation.
        _, _, missing_shard = check_shards([shards[0]], manifest, 128, "relu", 2, 24000)
        assert missing_shard, "expected fault on missing shard"

    print("self-test: OK (X.csv exact match, 2-block pair sum exact, shard validation & faults pass)")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--manifest", type=Path)
    ap.add_argument("--check-only", action="store_true")
    ap.add_argument("--hidden", type=int, default=128)
    ap.add_argument("--act", default="relu")
    ap.add_argument("--blocks-per-pair", type=int, default=2)
    ap.add_argument("--base-seed", type=int, default=24000)
    ap.add_argument("files", nargs="*", type=Path)
    args = ap.parse_args()

    if args.self_test:
        cmd_self_test()
        return

    if not args.manifest or not args.files:
        ap.error("--manifest and at least one shard file are required unless --self-test is passed")

    manifest = read_manifest(args.manifest)
    rows, timings, faults = check_shards(
        args.files, manifest, args.hidden, args.act, args.blocks_per_pair, args.base_seed
    )
    if faults:
        for msg in faults:
            print(msg, file=sys.stderr)
        sys.exit(2)
    if args.check_only:
        print("VALID")
        return

    res = head_to_head_by_pair(rows, len(manifest), args.blocks_per_pair)
    secs = [r[4] for r in rows]
    tsum = summarize_timings(timings)
    print(
        f"a23_h2h: {res['blocks']} blocks ({res['pairs']} pairs x {res['blocks_per_pair']}), "
        f"{res['games']} games, {sum(secs) / 3600.0:.2f} core-hours "
        f"({sum(secs) / len(secs):.2f} s mean, {max(secs):.2f} s max a block)"
    )
    print(
        f"s = {res['s'].numerator}/{res['s'].denominator} ({res['s_float']:.4f})  "
        f"deck-jackknife 95% [{res['jackknife'][0]:.4f}, {res['jackknife'][1]:.4f}] (SE={res['jack_se']:.5f})  "
        f"fixed-field pair 95% [{res['pair_ci'][0]:.4f}, {res['pair_ci'][1]:.4f}]"
    )
    if tsum is not None:
        print(
            f"latency (equal sims 6/25/10): learned {tsum['learned_mean_ms']:.3f} ms mean "
            f"(med block p50={tsum['learned_median_block_p50_ms']:.3f}, p95={tsum['learned_median_block_p95_ms']:.3f}), "
            f"material {tsum['material_mean_ms']:.3f} ms mean "
            f"(med block p50={tsum['material_median_block_p50_ms']:.3f}, p95={tsum['material_median_block_p95_ms']:.3f}), "
            f"ratio {tsum['mean_ratio']:.2f}x"
        )
    dec = {
        "s": f"{res['s'].numerator}/{res['s'].denominator}",
        "s_float": res["s_float"],
        "jackknife": list(res["jackknife"]),
        "pair_ci": list(res["pair_ci"]),
        "adopt": res["adopt"],
        "verdict": res["verdict"],
    }
    if tsum is not None:
        dec["latency"] = tsum
    print("DECISIONS " + json.dumps(dec))


if __name__ == "__main__":
    main()
