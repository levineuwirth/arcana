#!/usr/bin/env python3
"""a2_3_budget_ref.py — Paired 16/160 vs. 32/320 budget-agreement reference for A2.3.

    python3 -I arcana-ai/scripts/a2_3_budget_ref.py --self-test
    python3 -I arcana-ai/scripts/a2_3_budget_ref.py --a16 DIR_OR_FILE... --a32 DIR_OR_FILE...

Pairs `lab` rows emitted by `search::teacher_corpus` on `(game_key, decision_idx)`
between the 16/160 training corpus and the 32/320 relabel shards:
  - Validates `cfg` rows (`pimc 16/160/10` on `--a16`, `pimc 32/320/10` on `--a32`)
    so swapped inputs fail loudly instead of silently changing CE.
  - Parses `--a32` first (~3.6M rows) and streams `--a16` keeping only matching
    keys so the full 31M-row 16/160 corpus does not need to sit in RAM.
  - Rejects duplicate `(game_key, decision_idx)` rows, missing pairs, and any
    `(player, turn, legal_len)` or candidate-tag mismatch.

Reports:
  - Brier disagreement `E[(y_16 - y_32)^2]` — upper bound on 16/160's own
    sampling variance (carries both budgets' noise plus any budget bias;
    identical for mover-only and dual-perspective targets);
  - Clipped cross-entropy `H(y_16, clip(y_32, eps, 1 - eps))` (default `eps=1e-4`),
    paired self-entropy `H(y_16, y_16)`, and clipped excess CE — descriptive
    reference only, NOT a lower bound (no 1/N variance scaling is assumed because
    32/320 doubles both worlds and rollout cap);
  - Best-score correlation, mean absolute difference (in `[-1, 1]`), and
    first-strict-max top-1 candidate agreement.
"""

import argparse
import json
import math
import tempfile
from pathlib import Path

DEFAULT_CLIP = 1e-4
EXPECT_PIMC_16 = "pimc 16/160/10"
EXPECT_PIMC_32 = "pimc 32/320/10"


def expand_paths(inputs: list[Path]) -> list[Path]:
    out: list[Path] = []
    for p in inputs:
        if p.is_dir():
            out.extend(sorted(x for x in p.iterdir() if x.is_file()))
        else:
            out.append(p)
    return out


def first_strict_max(scores: list[float]) -> int:
    best = 0
    for i in range(1, len(scores)):
        if scores[i] > scores[best]:
            best = i
    return best


def _parse_lab_line(
    path: Path, lineno: int, parts: list[str]
) -> tuple[tuple[str, int], tuple[int, int, int, float, tuple[str, ...], int]]:
    if len(parts) < 9:
        raise ValueError(f"{path}:{lineno}: malformed lab row")
    key = parts[1]
    dec = int(parts[2])
    player = int(parts[3])
    turn = int(parts[4])
    legal_len = int(parts[5])
    best_v = max(-1.0, min(1.0, float(parts[7])))
    tags: list[str] = []
    scores: list[float] = []
    for tok in parts[8].split(";"):
        if not tok:
            continue
        tag, sc = tok.split(":", 1)
        tags.append(tag)
        scores.append(float(sc))
    if not scores:
        raise ValueError(f"{path}:{lineno}: empty candidates")
    return (key, dec), (player, turn, legal_len, best_v, tuple(tags), first_strict_max(scores))


def parse_lab_rows(
    paths: list[Path],
    expected_pimc: str | None = None,
    keep_keys: set[tuple[str, int]] | None = None,
) -> dict[tuple[str, int], tuple[int, int, int, float, tuple[str, ...], int]]:
    """Parse `lab` rows from `paths`, checking `cfg` budget and rejecting duplicates.
    When `keep_keys` is provided, only rows whose `(game_key, decision_idx)` is in
    `keep_keys` are retained (keeping RAM proportional to the relabel size)."""
    rows: dict[tuple[str, int], tuple[int, int, int, float, tuple[str, ...], int]] = {}
    for path in paths:
        saw_cfg = False
        with open(path, encoding="utf-8") as f:
            for lineno, line in enumerate(f, 1):
                if line.startswith("cfg\t"):
                    saw_cfg = True
                    if expected_pimc is not None:
                        tokens = line.rstrip("\n").split("\t")
                        if expected_pimc not in tokens:
                            raise ValueError(
                                f"{path}:{lineno}: cfg row does not match expected `{expected_pimc}`: {tokens}"
                            )
                    continue
                if not line.startswith("lab\t"):
                    continue
                parts = line.rstrip("\n").split("\t")
                if len(parts) < 9:
                    raise ValueError(f"{path}:{lineno}: malformed lab row")
                k = (parts[1], int(parts[2]))
                if keep_keys is not None and k not in keep_keys:
                    continue
                if k in rows:
                    raise ValueError(f"{path}:{lineno}: duplicate lab row for {k}")
                _, val = _parse_lab_line(path, lineno, parts)
                rows[k] = val
        if expected_pimc is not None and not saw_cfg:
            raise ValueError(f"{path}: missing cfg row (expected `{expected_pimc}`)")
    return rows


def binary_entropy(y: float) -> float:
    if y <= 0.0 or y >= 1.0:
        return 0.0
    return -(y * math.log(y) + (1.0 - y) * math.log(1.0 - y))


def clipped_ce(y_true: float, p_pred: float, eps: float) -> float:
    pc = min(1.0 - eps, max(eps, p_pred))
    return -(y_true * math.log(pc) + (1.0 - y_true) * math.log(1.0 - pc))


def compute_budget_reference(
    rows16: dict[tuple[str, int], tuple[int, int, int, float, tuple[str, ...], int]],
    rows32: dict[tuple[str, int], tuple[int, int, int, float, tuple[str, ...], int]],
    clip: float = DEFAULT_CLIP,
) -> dict:
    keys = sorted(rows32.keys())
    if not keys:
        raise ValueError("no lab rows in 32/320 input")
    missing = [k for k in keys if k not in rows16]
    if missing:
        raise ValueError(f"{len(missing)} 32/320 states missing from 16/160 input, first {missing[0]}")

    n = len(keys)
    v16_sum = 0.0
    v32_sum = 0.0
    v16_sq = 0.0
    v32_sq = 0.0
    v16_v32 = 0.0
    mae_sum = 0.0
    brier_sum = 0.0
    self_h_sum = 0.0
    clip_ce_sum = 0.0
    top1_agree = 0
    decided_y32 = 0

    for k in keys:
        p16, t16, l16, v16, tags16, top16 = rows16[k]
        p32, t32, l32, v32, tags32, top32 = rows32[k]
        if (p16, t16, l16) != (p32, t32, l32):
            raise ValueError(f"metadata mismatch on {k}: 16/160={(p16, t16, l16)} vs 32/320={(p32, t32, l32)}")
        if tags16 != tags32:
            raise ValueError(f"candidate tag mismatch on {k}: 16/160={tags16} vs 32/320={tags32}")

        v16_sum += v16
        v32_sum += v32
        v16_sq += v16 * v16
        v32_sq += v32 * v32
        v16_v32 += v16 * v32
        mae_sum += abs(v16 - v32)

        y16 = (v16 + 1.0) / 2.0
        y32 = (v32 + 1.0) / 2.0
        if y32 <= 0.0 or y32 >= 1.0:
            decided_y32 += 1
        brier_sum += (y16 - y32) ** 2
        self_h_sum += binary_entropy(y16)
        clip_ce_sum += clipped_ce(y16, y32, clip)
        if top16 == top32:
            top1_agree += 1

    m16 = v16_sum / n
    m32 = v32_sum / n
    cov = v16_v32 / n - m16 * m32
    sd16 = math.sqrt(max(0.0, v16_sq / n - m16 * m16))
    sd32 = math.sqrt(max(0.0, v32_sq / n - m32 * m32))
    corr = (cov / (sd16 * sd32)) if (sd16 > 0.0 and sd32 > 0.0) else 0.0

    paired_self_h = self_h_sum / n
    paired_clip_ce = clip_ce_sum / n
    return {
        "n_paired": n,
        "decided_y32_count": decided_y32,
        "clip": clip,
        "score_corr": corr,
        "score_mae": mae_sum / n,
        "top1_agreement": top1_agree / n,
        "top1_agree_count": top1_agree,
        "brier_disagreement_upper_bound": brier_sum / n,
        "paired_self_entropy": paired_self_h,
        "paired_clipped_ce": paired_clip_ce,
        "paired_clipped_excess_ce": paired_clip_ce - paired_self_h,
    }


def cmd_self_test() -> None:
    with tempfile.TemporaryDirectory() as td:
        p = Path(td)
        f16 = p / "s16.tsv"
        f32 = p / "s32.tsv"
        # Include an unmatched extra row in s16 (testing streaming filter) and a
        # decided y32=1.0 state where unclipped H(y16, y32) would be +inf.
        f16.write_text(
            "cfg\tcorpus\tfield\tbase 20000\treps 0..32\tshard 0/1\tstride 1\tpimc 16/160/10\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t0.6000\t0:0.6000;1:0.2000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.2000\t0:0.2000;p2:0.1000\n"
            "lab\tfield:0:9\t1\t0\t1\t2\t0\t0.0000\t0:0.0000;1:-0.1000\n",
            encoding="utf-8",
        )
        f32.write_text(
            "cfg\tcorpus\tfield\tbase 20000\treps 0..4\tshard 0/1\tstride 1\tpimc 32/320/10\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.0000\t0:-0.1000;p2:0.0000\n",
            encoding="utf-8",
        )
        r32 = parse_lab_rows([f32], expected_pimc=EXPECT_PIMC_32)
        r16 = parse_lab_rows([f16], expected_pimc=EXPECT_PIMC_16, keep_keys=set(r32.keys()))
        assert len(r16) == 2, f"streaming filter failed: kept {len(r16)} rows"
        res = compute_budget_reference(r16, r32, clip=1e-4)
        assert res["n_paired"] == 2
        assert res["decided_y32_count"] == 1
        assert res["top1_agree_count"] == 1 and abs(res["top1_agreement"] - 0.5) < 1e-12
        # y16 = [0.8, 0.6], y32 = [1.0, 0.5] -> Brier = ((0.2)^2 + (0.1)^2)/2 = 0.025
        assert abs(res["brier_disagreement_upper_bound"] - 0.025) < 1e-12
        assert math.isfinite(res["paired_clipped_ce"])
        assert res["paired_clipped_excess_ce"] > 0.0

        # Swapped inputs (--a16 and --a32 exchanged) must fail cfg check.
        try:
            parse_lab_rows([f16], expected_pimc=EXPECT_PIMC_32)
            raise AssertionError("expected swapped cfg failure")
        except ValueError:
            pass

        # Duplicate (game, decision) key must fail.
        f_dup = p / "s32_dup.tsv"
        f_dup.write_text(
            "cfg\tcorpus\tfield\tbase 20000\treps 0..4\tshard 0/1\tstride 1\tpimc 32/320/10\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n",
            encoding="utf-8",
        )
        try:
            parse_lab_rows([f_dup], expected_pimc=EXPECT_PIMC_32)
            raise AssertionError("expected duplicate lab failure")
        except ValueError:
            pass

        # Mismatched candidate tag must raise.
        f_bad = p / "s32_bad.tsv"
        f_bad.write_text(
            "cfg\tcorpus\tfield\tbase 20000\treps 0..4\tshard 0/1\tstride 1\tpimc 32/320/10\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;p3:0.1000\n",
            encoding="utf-8",
        )
        try:
            compute_budget_reference(r16, parse_lab_rows([f_bad], expected_pimc=EXPECT_PIMC_32))
            raise AssertionError("expected tag mismatch failure")
        except ValueError:
            pass

    print("self-test: OK (exact Brier upper bound, finite clipped CE, streaming filter, cfg/dup/tag guards pass)")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--a16", nargs="+", type=Path)
    ap.add_argument("--a32", nargs="+", type=Path)
    ap.add_argument("--clip", type=float, default=DEFAULT_CLIP)
    args = ap.parse_args()

    if args.self_test:
        cmd_self_test()
        return
    if not args.a16 or not args.a32:
        ap.error("--a16 and --a32 are required unless --self-test is passed")

    # Parse 32/320 first so --a16 streaming retains only paired keys.
    r32 = parse_lab_rows(expand_paths(args.a32), expected_pimc=EXPECT_PIMC_32)
    r16 = parse_lab_rows(expand_paths(args.a16), expected_pimc=EXPECT_PIMC_16, keep_keys=set(r32.keys()))
    res = compute_budget_reference(r16, r32, clip=args.clip)
    print(json.dumps(res, indent=2))


if __name__ == "__main__":
    main()
