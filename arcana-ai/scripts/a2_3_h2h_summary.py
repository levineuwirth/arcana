#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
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
import hashlib
import json
import math
import re
import statistics
import sys
import tempfile
from pathlib import Path

F = fractions.Fraction
POINTS = {"0": 0, "0.5": 1, "1": 2}  # as half-points
Z_975 = 1.96
SCALES_BROAD_RE = re.compile(r"Scales|Golgari")
SCALES_STRICT_RE = re.compile(r"Scales|Hardened")


def pairs_of(n: int) -> list[tuple[int, int]]:
    return [(i, j) for i in range(n) for j in range(i + 1, n)]


def read_manifest(path: Path) -> list[tuple[int, str]]:
    with open(path, encoding="utf-8") as f:
        return [(int(r["index"]), r["name"]) for r in csv.DictReader(f)]


def expected_config_prefix(
    hidden: int,
    act: str,
    blocks_per_pair: int,
    base_seed: int,
    encoder: str | None = None,
    model_sha: str | None = None,
) -> str:
    enc_part = f"encoder={encoder}," if encoder is not None else ""
    sha_part = f"model_sha={model_sha}," if model_sha is not None else ""
    return (
        f"config,a23_h2h,hidden={hidden},act={act},{enc_part}{sha_part}vmc=6/25/10,mode=sampled,"
        f"blocks_per_pair={blocks_per_pair},base_seed={base_seed},"
    )


MODEL_SHA_RE = re.compile(r"^[0-9a-f]{64}$")


def _match_config_shard(
    line: str,
    hidden: int,
    act: str,
    blocks_per_pair: int,
    base_seed: int,
    encoder: str | None,
    model_sha: str | None = None,
) -> tuple[str | None, str | None, str] | None:
    """Match a config line and return `(matched_encoder, matched_model_sha, shard_str)` or `None`.
    Accepts legacy A2.3 rows (no `encoder=` / `model_sha=`), A2.4 rows with `encoder=`,
    and A2.4 rows with both `encoder=` and `model_sha=<64-hex>`, enforcing `encoder`
    and `model_sha` whenever explicitly supplied."""
    head = f"config,a23_h2h,hidden={hidden},act={act},"
    tail = f"vmc=6/25/10,mode=sampled,blocks_per_pair={blocks_per_pair},base_seed={base_seed},"
    if not line.startswith(head):
        return None
    rest = line[len(head):]
    matched_enc: str | None = None
    matched_sha: str | None = None
    if rest.startswith("encoder="):
        comma = rest.find(",")
        if comma < 0:
            return None
        enc_val = rest[len("encoder="):comma]
        if enc_val not in ("printed_pt", "computed_pt", "basic_e3"):
            return None
        matched_enc = enc_val
        rest = rest[comma + 1:]
    if rest.startswith("model_sha="):
        comma = rest.find(",")
        if comma < 0:
            return None
        sha_val = rest[len("model_sha="):comma]
        if not MODEL_SHA_RE.match(sha_val):
            return None
        matched_sha = sha_val
        rest = rest[comma + 1:]
    if not rest.startswith(tail):
        return None
    if encoder is not None and matched_enc != encoder:
        return None
    if model_sha is not None and matched_sha != model_sha.lower():
        return None
    return matched_enc, matched_sha, rest[len(tail):]


def parse_fill_pairs(spec: str | None, n: int) -> set[tuple[int, int]]:
    """Parse a comma-separated list of unordered pairs `i:j` (`0 <= i < j < n`)."""
    if not spec:
        return set()
    out: set[tuple[int, int]] = set()
    for tok in spec.split(","):
        tok = tok.strip()
        if not tok:
            raise ValueError(f"empty token in fill-pairs {spec!r}")
        parts = tok.split(":")
        if len(parts) != 2:
            raise ValueError(f"malformed pair {tok!r} in fill-pairs (expected i:j)")
        try:
            i, j = int(parts[0]), int(parts[1])
        except ValueError as e:
            raise ValueError(f"non-integer pair {tok!r} in fill-pairs") from e
        if not (0 <= i < j < n):
            raise ValueError(f"pair ({i}, {j}) outside manifest range 0..{n}")
        if (i, j) in out:
            raise ValueError(f"duplicate pair ({i}, {j}) in fill-pairs")
        out.add((i, j))
    return out


def _file_sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def check_shards(
    paths: list[Path],
    manifest: list[tuple[int, str]],
    hidden: int,
    act: str,
    blocks_per_pair: int,
    base_seed: int,
    encoder: str | None = None,
    model_sha: str | None = None,
    allow_missing_fill: str | None = None,
    fill_pairs: set[tuple[int, int]] | None = None,
    max_missing_pairs: int = 4,
    require_ok: bool = False,
) -> tuple[list[tuple[int, int, int, tuple[int, int, int, int], float]], list[tuple], list[str], dict]:
    n = len(manifest)
    pair_index = {p: k for k, p in enumerate(pairs_of(n))}
    rows = []
    timings = []
    faults = []
    seen: dict[tuple[int, int, int], int] = {}
    seen_encoders: set[str | None] = set()
    seen_shas: set[str | None] = set()

    if require_ok and model_sha is None:
        faults.append("--require-ok requires explicit --model-sha")
    if allow_missing_fill is not None and not fill_pairs:
        faults.append("--allow-missing-fill requires explicit --fill-pairs naming the timed-out/OOM pairs")
    if allow_missing_fill is None and fill_pairs:
        faults.append("--fill-pairs requires --allow-missing-fill {high,low}")

    for path in paths:
        if require_ok:
            ok_path = Path(str(path) + ".ok")
            if not ok_path.is_file():
                faults.append(f"{path}: missing .ok sidecar {ok_path}")
            else:
                want_csv_sha = ok_path.read_text(encoding="utf-8").strip().lower()
                got_csv_sha = _file_sha256(path)
                if not MODEL_SHA_RE.match(want_csv_sha) or want_csv_sha != got_csv_sha:
                    faults.append(f"{path}: .ok sha256 mismatch (sidecar={want_csv_sha!r}, actual={got_csv_sha!r})")
            msha_path = Path(str(path) + ".model_sha")
            if not msha_path.is_file():
                faults.append(f"{path}: missing .model_sha sidecar {msha_path}")
            else:
                side_sha = msha_path.read_text(encoding="utf-8").strip().lower()
                if not MODEL_SHA_RE.match(side_sha):
                    faults.append(f"{path}: malformed .model_sha sidecar {side_sha!r}")
                elif model_sha is not None and side_sha != model_sha.lower():
                    faults.append(f"{path}: .model_sha {side_sha} != expected {model_sha.lower()}")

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
                    matched = _match_config_shard(
                        line, hidden, act, blocks_per_pair, base_seed, encoder, model_sha
                    )
                    if matched is None:
                        faults.append(f"{where}: config row does not match registered prefix")
                        continue
                    matched_enc, matched_sha, shard_str = matched
                    seen_encoders.add(matched_enc)
                    seen_shas.add(matched_sha)
                    try:
                        k, K = (int(x) for x in shard_str.split("/"))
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
    missing_pair_set = {(i, j) for (i, j, _d) in missing}
    named_pairs = fill_pairs or set()
    filled_pairs: list[list[int]] = []
    filled_blocks = 0
    if allow_missing_fill is None:
        if missing:
            faults.append(f"{len(missing)} of {len(wanted)} (pair, block) entries missing, first {missing[0]}")
    else:
        if allow_missing_fill not in ("high", "low"):
            faults.append(f"invalid allow_missing_fill {allow_missing_fill!r}")
        elif len(named_pairs) > max_missing_pairs:
            faults.append(
                f"{len(named_pairs)} named fill pairs exceeds --max-missing-pairs={max_missing_pairs}"
            )
        elif missing_pair_set != named_pairs:
            extra_missing = sorted(missing_pair_set - named_pairs)
            not_missing = sorted(named_pairs - missing_pair_set)
            faults.append(
                f"missing pairs do not match --fill-pairs (unexpected missing: {extra_missing}; "
                f"named but complete: {not_missing})"
            )
        else:
            fill_hp = (2, 2, 2, 2) if allow_missing_fill == "high" else (0, 0, 0, 0)
            for i, j, d in missing:
                rows.append((i, j, d, fill_hp, 0.0))
            filled_pairs = [[i, j] for (i, j) in sorted(missing_pair_set)]
            filled_blocks = len(missing)
    if len(seen_encoders) > 1:
        faults.append(f"mixed encoder tags across shards: {sorted(str(e) for e in seen_encoders)}")
    if len(seen_shas) > 1:
        faults.append(f"mixed model_sha tags across shards: {sorted(str(s) for s in seen_shas)}")
    if not rows:
        faults.append("no block rows")
    meta = {
        "encoder": next(iter(seen_encoders)) if len(seen_encoders) == 1 else None,
        "model_sha": next(iter(seen_shas)) if len(seen_shas) == 1 else None,
        "fill_mode": allow_missing_fill,
        "filled_pairs": filled_pairs,
        "filled_blocks": filled_blocks,
    }
    return rows, timings, faults, meta


def head_to_head_by_pair(
    rows: list[tuple[int, int, int, tuple[int, int, int, int], float]],
    n: int,
    blocks_per_pair: int,
    z_crit: float = Z_975,
) -> dict:
    """Sum half-points across all `blocks_per_pair` blocks per pair `(i, j)`,
    then compute exact point-rate, delete-one-deck jackknife CI at `z_crit`
    (default 1.96; use 2.241 for 2-candidate Bonferroni), and fixed-field
    pair-mean CI."""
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
    pair_half = z_crit * sd / math.sqrt(n_pairs)

    loo = []
    for k in range(n):
        kept = [v for (i, j), v in pair_hp.items() if k not in (i, j)]
        loo.append(F(sum(kept), hp_per_pair * len(kept)))
    mean_loo = sum(loo) / n
    jack_se = math.sqrt((n - 1) / n * sum(float(v - mean_loo) ** 2 for v in loo))
    jack_lo = float(s) - z_crit * jack_se
    jack_hi = float(s) + z_crit * jack_se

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
        "z_crit": z_crit,
        "jack_se": jack_se,
        "jackknife": (jack_lo, jack_hi),
        "pair_ci": (float(s) - pair_half, float(s) + pair_half),
        "adopt": adopt,
        "verdict": verdict,
    }


def _group_mask(manifest: list[tuple[int, str]], pattern: re.Pattern) -> list[bool]:
    return [bool(pattern.search(name)) for _idx, name in manifest]


def _ordered_hp(
    rows: list[tuple[int, int, int, tuple[int, int, int, int], float]],
) -> tuple[dict[tuple[int, int], int], dict[tuple[int, int], int]]:
    """Aggregate half-points by ordered `(learned_deck, material_deck)` seatings.
    In each block `(i, j, d)`, `g1, g2` have learned piloting `i` vs material `j`,
    and `g3, g4` have learned piloting `j` vs material `i`."""
    hp: dict[tuple[int, int], int] = {}
    cnt: dict[tuple[int, int], int] = {}
    for i, j, _d, g, _secs in rows:
        hp[(i, j)] = hp.get((i, j), 0) + g[0] + g[1]
        cnt[(i, j)] = cnt.get((i, j), 0) + 4  # 2 games * 2 half-points
        hp[(j, i)] = hp.get((j, i), 0) + g[2] + g[3]
        cnt[(j, i)] = cnt.get((j, i), 0) + 4
    return hp, cnt


def _jackknife_over_decks(
    decks: list[int],
    eval_excluding,
) -> float:
    m = len(decks)
    if m < 2:
        return 0.0
    vals = [eval_excluding(d) for d in decks]
    mean_v = sum(vals) / m
    return math.sqrt((m - 1) / m * sum((v - mean_v) ** 2 for v in vals))


def archetype_split(
    rows: list[tuple[int, int, int, tuple[int, int, int, int], float]],
    manifest: list[tuple[int, str]],
    pattern: re.Pattern,
    label: str,
) -> dict:
    """Compute the 2x2 seat-split (`learned` x `material` in {S, N}) and paired
    strength-free rates (`S-S`, `S-N`, `N-N`) with delete-one-deck jackknife SEs."""
    is_s = _group_mask(manifest, pattern)
    s_decks = [i for i, flag in enumerate(is_s) if flag]
    n_decks = [i for i, flag in enumerate(is_s) if not flag]
    ord_hp, ord_max = _ordered_hp(rows)

    def seat_rate(a_is_s: bool, b_is_s: bool, drop: int | None = None) -> tuple[float, int]:
        num = den = 0
        for (a, b), h in ord_hp.items():
            if drop is not None and (a == drop or b == drop):
                continue
            if is_s[a] == a_is_s and is_s[b] == b_is_s:
                num += h
                den += ord_max[(a, b)]
        return (num / den if den else 0.0), den // 2

    def paired_rate(kind: str, drop: int | None = None) -> tuple[float, int]:
        num = den = 0
        for (a, b), h in ord_hp.items():
            if drop is not None and (a == drop or b == drop):
                continue
            sa, sb = is_s[a], is_s[b]
            keep = (
                (kind == "S-S" and sa and sb)
                or (kind == "N-N" and not sa and not sb)
                or (kind == "S-N" and sa != sb)
                or (kind == "non_S_S" and not (sa and sb))
            )
            if keep:
                num += h
                den += ord_max[(a, b)]
        return (num / den if den else 0.0), den // 2

    cells = {}
    for key, a_s, b_s in [("S_vs_S", True, True), ("S_vs_N", True, False), ("N_vs_S", False, True), ("N_vs_N", False, False)]:
        rate, games = seat_rate(a_s, b_s)
        jk_decks = s_decks if (a_s and b_s) else (n_decks if (not a_s and not b_s) else list(range(len(manifest))))
        se = _jackknife_over_decks(jk_decks, lambda d, a_s=a_s, b_s=b_s: seat_rate(a_s, b_s, drop=d)[0])
        cells[key] = {"rate": rate, "games": games, "jack_se": se}

    paired = {}
    for kind, jk_decks in [
        ("S-S", s_decks),
        ("S-N", list(range(len(manifest)))),
        ("N-N", n_decks),
        ("non_S_S", list(range(len(manifest)))),
    ]:
        rate, games = paired_rate(kind)
        se = _jackknife_over_decks(jk_decks, lambda d, kind=kind: paired_rate(kind, drop=d)[0])
        paired[kind] = {"rate": rate, "games": games, "jack_se": se}

    return {
        "label": label,
        "n_scales": len(s_decks),
        "n_other": len(n_decks),
        "seat_cells": cells,
        "paired": paired,
    }


def paired_arm_diff(
    rows_arm: list[tuple[int, int, int, tuple[int, int, int, int], float]],
    rows_base: list[tuple[int, int, int, tuple[int, int, int, int], float]],
    manifest: list[tuple[int, str]],
    pattern: re.Pattern,
) -> dict:
    """Exact paired difference `(arm - base)` across identical unordered pairs
    and ordered seatings, with delete-one-deck jackknife 95% CIs."""
    n = len(manifest)
    is_s = _group_mask(manifest, pattern)
    s_decks = [i for i, flag in enumerate(is_s) if flag]
    n_decks = [i for i, flag in enumerate(is_s) if not flag]

    arm_hp, arm_max = _ordered_hp(rows_arm)
    base_hp, base_max = _ordered_hp(rows_base)
    if set(arm_hp.keys()) != set(base_hp.keys()) or arm_max != base_max:
        raise ValueError("baseline and arm do not cover the same (deck_a, deck_b) counts")

    def diff_over(pred, drop: int | None = None) -> float:
        num = den = 0
        for (a, b), h_arm in arm_hp.items():
            if drop is not None and (a == drop or b == drop):
                continue
            if pred(a, b):
                num += h_arm - base_hp[(a, b)]
                den += arm_max[(a, b)]
        return num / den if den else 0.0

    specs = [
        ("overall", lambda a, b: True, list(range(n))),
        ("S_vs_S", lambda a, b: is_s[a] and is_s[b], s_decks),
        ("S_vs_N", lambda a, b: is_s[a] and not is_s[b], list(range(n))),
        ("N_vs_S", lambda a, b: not is_s[a] and is_s[b], list(range(n))),
        ("N_vs_N", lambda a, b: not is_s[a] and not is_s[b], n_decks),
        ("paired_S_N", lambda a, b: is_s[a] != is_s[b], list(range(n))),
        ("non_S_S", lambda a, b: not (is_s[a] and is_s[b]), list(range(n))),
    ]
    out = {}
    for name, pred, jk_decks in specs:
        delta = diff_over(pred)
        se = _jackknife_over_decks(jk_decks, lambda d, pred=pred: diff_over(pred, drop=d))
        out[name] = {
            "delta": delta,
            "jack_se": se,
            "jackknife": [delta - Z_975 * se, delta + Z_975 * se],
        }
    return out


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

        rows, timings, faults, _meta = check_shards(shards, manifest, 128, "relu", 2, 24000)
        assert not faults, f"unexpected faults: {faults[:5]}"
        assert len(rows) == 4032 and len(timings) == 4032
        tsum = summarize_timings(timings)
        assert abs(tsum["learned_mean_ms"] - 2.4) < 1e-9 and abs(tsum["mean_ratio"] - 1.2) < 1e-9

        # Wrong base seed must fail validation.
        _, _, bad_seed, _ = check_shards(shards, manifest, 128, "relu", 2, 3000)
        assert bad_seed, "expected fault on wrong base_seed"

        # Missing shard must fail validation.
        _, _, missing_shard, _ = check_shards([shards[0]], manifest, 128, "relu", 2, 24000)
        assert missing_shard, "expected fault on missing shard"

        # 4. A2.4 config rows with explicit `encoder=computed_pt` + `model_sha=` + strict guards + archetype split + paired diff.
        sha_a = "a" * 64
        sha_b = "b" * 64
        shards_a24 = [td_path / "a24_0.csv", td_path / "a24_1.csv"]
        for k, sp in enumerate(shards_a24):
            with open(sp, "w", encoding="utf-8") as f:
                f.write(expected_config_prefix(128, "relu", 2, 27000, "computed_pt", sha_a) + f"{k}/2\n")
                for idx, name in manifest:
                    f.write(f"deck,{idx},{name}\n")
                for i, j, d, hp, secs in x_rows_2:
                    if p_idx[(i, j)] % 2 == k:
                        pts = ",".join("1" if v == 2 else ("0.5" if v == 1 else "0") for v in hp)
                        f.write(f"block,{i},{j},{d},{pts},{secs:.3f}\n")
        rows_a24, _, faults_a24, meta_a24 = check_shards(
            shards_a24, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a
        )
        assert not faults_a24, f"unexpected A2.4 faults: {faults_a24[:5]}"
        assert meta_a24["model_sha"] == sha_a and meta_a24["encoder"] == "computed_pt"
        _, _, bad_enc, _ = check_shards(shards_a24, manifest, 128, "relu", 2, 27000, encoder="printed_pt", model_sha=sha_a)
        assert bad_enc, "expected fault when --encoder mismatches shard config"
        _, _, bad_sha, _ = check_shards(shards_a24, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_b)
        assert bad_sha, "expected fault when --model-sha mismatches shard config"

        # 5. Missing-pair fill bounds: named pairs + .ok/.model_sha sidecar guards + cross-arm bounds.
        arm_miss = [td_path / "arm_m0.csv", td_path / "arm_m1.csv"]
        base_miss = [td_path / "base_m0.csv", td_path / "base_m1.csv"]
        for k in (0, 1):
            with open(arm_miss[k], "w", encoding="utf-8") as fa, open(base_miss[k], "w", encoding="utf-8") as fb:
                fa.write(expected_config_prefix(128, "relu", 2, 27000, "computed_pt", sha_a) + f"{k}/2\n")
                fb.write(expected_config_prefix(128, "relu", 2, 27000, "printed_pt", sha_b) + f"{k}/2\n")
                for idx, name in manifest:
                    fa.write(f"deck,{idx},{name}\n")
                    fb.write(f"deck,{idx},{name}\n")
                for i, j, d, hp, secs in x_rows_2:
                    if p_idx[(i, j)] % 2 != k:
                        continue
                    pts = ",".join("1" if v == 2 else ("0.5" if v == 1 else "0") for v in hp)
                    if (i, j) != (0, 1):
                        fa.write(f"block,{i},{j},{d},{pts},{secs:.3f}\n")
                    if (i, j) != (0, 2):
                        fb.write(f"block,{i},{j},{d},{pts},{secs:.3f}\n")
            for p_sh, m_sha in ((arm_miss[k], sha_a), (base_miss[k], sha_b)):
                Path(str(p_sh) + ".ok").write_text(_file_sha256(p_sh) + "\n", encoding="utf-8")
                Path(str(p_sh) + ".model_sha").write_text(m_sha + "\n", encoding="utf-8")

        # Strict mode fails on missing pair.
        _, _, f_strict, _ = check_shards(arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a)
        assert f_strict, "strict mode must reject missing pair"
        # Fill without named --fill-pairs fails.
        _, _, f_unnamed, _ = check_shards(
            arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a,
            allow_missing_fill="low",
        )
        assert f_unnamed, "fill without named pairs must fail"
        # Wrong named pair (or extra unexpected missing pair) fails.
        _, _, f_wrong_pair, _ = check_shards(
            arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a,
            allow_missing_fill="low", fill_pairs={(0, 2)},
        )
        assert f_wrong_pair, "wrong named fill pair must fail"
        _, _, f_extra_named, _ = check_shards(
            arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a,
            allow_missing_fill="low", fill_pairs={(0, 1), (0, 3)},
        )
        assert f_extra_named, "naming a complete pair in fill_pairs must fail"
        # Exceeding max_missing_pairs fails loudly.
        _, _, f_cap, _ = check_shards(
            arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a,
            allow_missing_fill="low", fill_pairs={(0, 1)}, max_missing_pairs=0,
        )
        assert f_cap, "max_missing_pairs=0 must reject 1 missing pair"
        # Cross-arm conservative (arm-low vs base-high) and optimistic (arm-high vs base-low) bounds with --require-ok.
        r_al, _, f1, m1 = check_shards(
            arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a,
            allow_missing_fill="low", fill_pairs={(0, 1)}, require_ok=True,
        )
        r_bh, _, f2, m2 = check_shards(
            base_miss, manifest, 128, "relu", 2, 27000, encoder="printed_pt", model_sha=sha_b,
            allow_missing_fill="high", fill_pairs={(0, 2)}, require_ok=True,
        )
        r_ah, _, f3, _ = check_shards(
            arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a,
            allow_missing_fill="high", fill_pairs={(0, 1)}, require_ok=True,
        )
        r_bl, _, f4, _ = check_shards(
            base_miss, manifest, 128, "relu", 2, 27000, encoder="printed_pt", model_sha=sha_b,
            allow_missing_fill="low", fill_pairs={(0, 2)}, require_ok=True,
        )
        assert not (f1 or f2 or f3 or f4), f"unexpected faults: {f1 + f2 + f3 + f4}"
        assert m1["filled_pairs"] == [[0, 1]] and m2["filled_pairs"] == [[0, 2]]
        d_lo = paired_arm_diff(r_al, r_bh, manifest, SCALES_BROAD_RE)["overall"]["delta"]
        d_hi = paired_arm_diff(r_ah, r_bl, manifest, SCALES_BROAD_RE)["overall"]["delta"]
        assert d_lo <= 0.0 <= d_hi and abs((d_hi - d_lo) - (2.0 / 2016.0)) < 1e-12
        # Corrupted .ok sidecar must fail under --require-ok.
        Path(str(arm_miss[0]) + ".ok").write_text("0" * 64 + "\n", encoding="utf-8")
        _, _, f_bad_ok, _ = check_shards(
            arm_miss, manifest, 128, "relu", 2, 27000, encoder="computed_pt", model_sha=sha_a,
            allow_missing_fill="low", fill_pairs={(0, 1)}, require_ok=True,
        )
        assert f_bad_ok, "corrupted .ok must fail under --require-ok"

        sp_broad = archetype_split(rows_a24, manifest, SCALES_BROAD_RE, "Scales|Golgari")
        sp_strict = archetype_split(rows_a24, manifest, SCALES_STRICT_RE, "Scales|Hardened")
        assert sp_broad["n_scales"] == 27 and sp_broad["n_other"] == 37
        assert sp_strict["n_scales"] == 24 and sp_strict["n_other"] == 40
        diff_self = paired_arm_diff(rows_a24, rows_a24, manifest, SCALES_BROAD_RE)
        assert abs(diff_self["overall"]["delta"]) < 1e-12 and abs(diff_self["overall"]["jack_se"]) < 1e-12

        # A2.5 guards: encoder=basic_e3 with hidden=256 and custom z_crit=2.241.
        sha_e3 = "c" * 64
        e3_shards = []
        for k in range(2):
            fp = td_path / f"e3_{k}.csv"
            lines = [expected_config_prefix(256, "relu", 2, 28000, encoder="basic_e3", model_sha=sha_e3) + f"{k}/2"]
            lines += [f"deck,{idx},{name}" for idx, name in manifest]
            for pidx, (i, j) in enumerate(pairs_of(n)):
                if pidx % 2 == k:
                    lines.append(f"block,{i},{j},0,1,1,0,0,1.000")
                    lines.append(f"block,{i},{j},1,1,1,0,0,1.000")
            fp.write_text("\n".join(lines) + "\n", encoding="utf-8")
            e3_shards.append(fp)
        rows_e3, _, faults_e3, meta_e3 = check_shards(
            e3_shards, manifest, 256, "relu", 2, 28000, encoder="basic_e3", model_sha=sha_e3
        )
        assert not faults_e3 and meta_e3["encoder"] == "basic_e3"
        res_z = head_to_head_by_pair(rows_e3, n, 2, z_crit=2.241)
        assert res_z["z_crit"] == 2.241 and res_z["s"] == F(1, 2)

    print("self-test: OK (X.csv exact match, 2-block pair sum exact, A2.4/A2.5 encoder/sha/ok/named-fills/z_crit/split/diff & faults pass)")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--manifest", type=Path)
    ap.add_argument("--check-only", action="store_true")
    ap.add_argument("--hidden", type=int, default=128)
    ap.add_argument("--act", default="relu")
    ap.add_argument("--encoder", choices=["printed_pt", "computed_pt", "basic_e3"], default=None)
    ap.add_argument("--model-sha", default=None)
    ap.add_argument("--blocks-per-pair", type=int, default=2)
    ap.add_argument("--base-seed", type=int, default=24000)
    ap.add_argument("--z-crit", type=float, default=Z_975, help="Critical z for jackknife CI (default 1.96; e.g. 2.241 for 2-arm Bonferroni)")
    ap.add_argument("--allow-missing-fill", choices=["high", "low"], default=None)
    ap.add_argument("--fill-pairs", default=None, help="Comma-separated i:j missing pairs authorized for fill")
    ap.add_argument("--max-missing-pairs", type=int, default=4)
    ap.add_argument("--require-ok", action="store_true", help="Verify .ok and .model_sha sidecars on every shard")
    ap.add_argument("--archetype-split", action="store_true")
    ap.add_argument("--compare-baseline", type=Path, nargs="+", default=None)
    ap.add_argument("--baseline-hidden", type=int, default=None, help="Baseline hidden width if different from --hidden")
    ap.add_argument("--baseline-encoder", choices=["printed_pt", "computed_pt", "basic_e3"], default=None)
    ap.add_argument("--baseline-model-sha", default=None)
    ap.add_argument("--baseline-missing-fill", choices=["high", "low"], default=None)
    ap.add_argument("--baseline-fill-pairs", default=None, help="Comma-separated i:j missing baseline pairs authorized for fill")
    ap.add_argument("--allow-same-model-sha", action="store_true", help="Allow comparing an arm against the same model_sha")
    ap.add_argument("files", nargs="*", type=Path)
    args = ap.parse_args()

    if args.self_test:
        cmd_self_test()
        return

    if not args.manifest or not args.files:
        ap.error("--manifest and at least one shard file are required unless --self-test is passed")

    manifest = read_manifest(args.manifest)
    try:
        arm_fill_pairs = parse_fill_pairs(args.fill_pairs, len(manifest))
        base_fill_pairs = parse_fill_pairs(args.baseline_fill_pairs, len(manifest))
    except ValueError as e:
        print(str(e), file=sys.stderr)
        sys.exit(2)

    rows, timings, faults, arm_meta = check_shards(
        args.files,
        manifest,
        args.hidden,
        args.act,
        args.blocks_per_pair,
        args.base_seed,
        encoder=args.encoder,
        model_sha=args.model_sha,
        allow_missing_fill=args.allow_missing_fill,
        fill_pairs=arm_fill_pairs,
        max_missing_pairs=args.max_missing_pairs,
        require_ok=args.require_ok,
    )
    if faults:
        for msg in faults:
            print(msg, file=sys.stderr)
        sys.exit(2)

    base_rows = None
    base_meta = None
    if args.compare_baseline:
        base_hidden = args.baseline_hidden if args.baseline_hidden is not None else args.hidden
        base_rows, _bt, bfaults, base_meta = check_shards(
            args.compare_baseline,
            manifest,
            base_hidden,
            args.act,
            args.blocks_per_pair,
            args.base_seed,
            encoder=args.baseline_encoder,
            model_sha=args.baseline_model_sha,
            allow_missing_fill=args.baseline_missing_fill,
            fill_pairs=base_fill_pairs,
            max_missing_pairs=args.max_missing_pairs,
            require_ok=args.require_ok,
        )
        if bfaults:
            for msg in bfaults:
                print(f"baseline: {msg}", file=sys.stderr)
            sys.exit(2)
        if (
            not args.allow_same_model_sha
            and arm_meta["model_sha"] is not None
            and base_meta["model_sha"] is not None
            and arm_meta["model_sha"] == base_meta["model_sha"]
        ):
            print(
                f"arm and baseline carry identical model_sha {arm_meta['model_sha']} "
                "(pass --allow-same-model-sha to override)",
                file=sys.stderr,
            )
            sys.exit(2)

    if args.check_only:
        print("VALID")
        return

    res = head_to_head_by_pair(rows, len(manifest), args.blocks_per_pair, z_crit=args.z_crit)
    secs = [r[4] for r in rows]
    tsum = summarize_timings(timings)
    print(
        f"a23_h2h: {res['blocks']} blocks ({res['pairs']} pairs x {res['blocks_per_pair']}), "
        f"{res['games']} games, {sum(secs) / 3600.0:.2f} core-hours "
        f"({sum(secs) / len(secs):.2f} s mean, {max(secs):.2f} s max a block)"
    )
    if arm_meta["filled_blocks"] > 0:
        print(
            f"missing_fill ({arm_meta['fill_mode']}): {arm_meta['filled_blocks']} blocks "
            f"across {len(arm_meta['filled_pairs'])} pairs {arm_meta['filled_pairs']}"
        )
    print(
        f"s = {res['s'].numerator}/{res['s'].denominator} ({res['s_float']:.4f})  "
        f"deck-jackknife (z={res['z_crit']:.3f}) [{res['jackknife'][0]:.4f}, {res['jackknife'][1]:.4f}] (SE={res['jack_se']:.5f})  "
        f"fixed-field pair [{res['pair_ci'][0]:.4f}, {res['pair_ci'][1]:.4f}]"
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
        "z_crit": res["z_crit"],
        "jackknife": list(res["jackknife"]),
        "pair_ci": list(res["pair_ci"]),
        "adopt": res["adopt"],
        "verdict": res["verdict"],
    }
    if arm_meta["encoder"] is not None:
        dec["encoder"] = arm_meta["encoder"]
    if arm_meta["model_sha"] is not None:
        dec["model_sha"] = arm_meta["model_sha"]
    if arm_meta["filled_blocks"] > 0:
        dec["missing_fill"] = {
            "mode": arm_meta["fill_mode"],
            "filled_blocks": arm_meta["filled_blocks"],
            "filled_pairs": arm_meta["filled_pairs"],
        }
    if tsum is not None:
        dec["latency"] = tsum
    if args.archetype_split:
        sp_broad = archetype_split(rows, manifest, SCALES_BROAD_RE, "Scales|Golgari")
        sp_strict = archetype_split(rows, manifest, SCALES_STRICT_RE, "Scales|Hardened")
        dec["archetype_split"] = {"broad_27": sp_broad, "strict_24": sp_strict}
        for sp in (sp_broad, sp_strict):
            sc = sp["seat_cells"]
            pr = sp["paired"]
            print(
                f"split ({sp['label']}, {sp['n_scales']}/{sp['n_other']}): "
                f"seat S-S={sc['S_vs_S']['rate']:.4f} S-N={sc['S_vs_N']['rate']:.4f} "
                f"N-S={sc['N_vs_S']['rate']:.4f} N-N={sc['N_vs_N']['rate']:.4f} | "
                f"paired S-S={pr['S-S']['rate']:.4f} (SE={pr['S-S']['jack_se']:.4f}) "
                f"S-N={pr['S-N']['rate']:.4f} (SE={pr['S-N']['jack_se']:.4f}) "
                f"N-N={pr['N-N']['rate']:.4f} (SE={pr['N-N']['jack_se']:.4f})"
            )
    if base_rows is not None:
        diff_broad = paired_arm_diff(rows, base_rows, manifest, SCALES_BROAD_RE)
        diff_strict = paired_arm_diff(rows, base_rows, manifest, SCALES_STRICT_RE)
        dec["paired_diff"] = {
            "arm_fill": arm_meta["fill_mode"],
            "arm_filled_pairs": arm_meta["filled_pairs"],
            "arm_filled_blocks": arm_meta["filled_blocks"],
            "baseline_fill": base_meta["fill_mode"] if base_meta else None,
            "baseline_filled_pairs": base_meta["filled_pairs"] if base_meta else [],
            "baseline_filled_blocks": base_meta["filled_blocks"] if base_meta else 0,
            "baseline_model_sha": base_meta["model_sha"] if base_meta else None,
            "broad_27": diff_broad,
            "strict_24": diff_strict,
        }
        d0 = diff_broad["overall"]
        print(
            f"paired diff vs baseline (broad 27, arm_fill={arm_meta['fill_mode']} {arm_meta['filled_pairs']}, "
            f"base_fill={base_meta['fill_mode']} {base_meta['filled_pairs']}): "
            f"overall {d0['delta']:+.4f} [{d0['jackknife'][0]:+.4f}, {d0['jackknife'][1]:+.4f}] | "
            f"S-S {diff_broad['S_vs_S']['delta']:+.4f} paired_S_N {diff_broad['paired_S_N']['delta']:+.4f} "
            f"(S-N {diff_broad['S_vs_N']['delta']:+.4f}, N-S {diff_broad['N_vs_S']['delta']:+.4f}) "
            f"N-N {diff_broad['N_vs_N']['delta']:+.4f}"
        )
    print("DECISIONS " + json.dumps(dec))


if __name__ == "__main__":
    main()
