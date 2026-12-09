#!/usr/bin/env python3
"""a2_3_budget_ref.py — Paired 16/160 vs. 32/320 budget-agreement reference for A2.3.

    python3 -I arcana-ai/scripts/a2_3_budget_ref.py --self-test
    python3 -I arcana-ai/scripts/a2_3_budget_ref.py --a16 DIR_OR_FILE... --a32 DIR_OR_FILE...

Pairs `lab` rows emitted by `search::teacher_corpus` on `(game_key, decision_idx)`
between the 16/160 training corpus and the 32/320 relabel shards, validates
`(player, turn, legal_len)` and candidate tags on every paired state, and reports:
  - Brier disagreement `E[(y_16 - y_32)^2]` — an upper bound on 16/160's own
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
import sys
import tempfile
from pathlib import Path

DEFAULT_CLIP = 1e-4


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


def parse_lab_rows(paths: list[Path]) -> dict[tuple[str, int], tuple[int, int, int, float, list[str], int]]:
    """Map (game_key, decision_idx) -> (player, turn, legal_len, best_score, tags, top1_idx)."""
    rows: dict[tuple[str, int], tuple[int, int, int, float, list[str], int]] = {}
    for path in paths:
        with open(path, encoding="utf-8") as f:
            for lineno, line in enumerate(f, 1):
                if not line.startswith("lab\t"):
                    continue
                parts = line.rstrip("\n").split("\t")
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
                rows[(key, dec)] = (player, turn, legal_len, best_v, tags, first_strict_max(scores))
    return rows


def binary_entropy(y: float) -> float:
    if y <= 0.0 or y >= 1.0:
        return 0.0
    return -(y * math.log(y) + (1.0 - y) * math.log(1.0 - y))


def clipped_ce(y_true: float, p_pred: float, eps: float) -> float:
    pc = min(1.0 - eps, max(eps, p_pred))
    return -(y_true * math.log(pc) + (1.0 - y_true) * math.log(1.0 - pc))


def compute_budget_reference(
    rows16: dict[tuple[str, int], tuple[int, int, int, float, list[str], int]],
    rows32: dict[tuple[str, int], tuple[int, int, int, float, list[str], int]],
    clip: float = DEFAULT_CLIP,
) -> dict:
    # Pair every state present in the 32/320 relabel against its 16/160 twin.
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
        # Include a fully decided y32=1.0 (v32=1.0) state where unclipped H(y16, y32) would be +inf.
        f16.write_text(
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t0.6000\t0:0.6000;1:0.2000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.2000\t0:0.2000;p2:0.1000\n",
            encoding="utf-8",
        )
        f32.write_text(
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.0000\t0:-0.1000;p2:0.0000\n",
            encoding="utf-8",
        )
        r16 = parse_lab_rows([f16])
        r32 = parse_lab_rows([f32])
        res = compute_budget_reference(r16, r32, clip=1e-4)
        assert res["n_paired"] == 2
        assert res["decided_y32_count"] == 1
        assert res["top1_agree_count"] == 1 and abs(res["top1_agreement"] - 0.5) < 1e-12
        # y16 = [0.8, 0.6], y32 = [1.0, 0.5] -> Brier = ((0.2)^2 + (0.1)^2)/2 = 0.025
        assert abs(res["brier_disagreement_upper_bound"] - 0.025) < 1e-12
        assert math.isfinite(res["paired_clipped_ce"])
        assert res["paired_clipped_excess_ce"] > 0.0

        # Mismatched candidate tag must raise.
        f_bad = p / "s32_bad.tsv"
        f_bad.write_text(
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;p3:0.1000\n",
            encoding="utf-8",
        )
        try:
            compute_budget_reference(r16, parse_lab_rows([f_bad]))
            raise AssertionError("expected tag mismatch failure")
        except ValueError:
            pass

    print("self-test: OK (exact Brier upper bound, finite clipped CE on decided y32=1, tag guard passes)")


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

    r16 = parse_lab_rows(expand_paths(args.a16))
    r32 = parse_lab_rows(expand_paths(args.a32))
    res = compute_budget_reference(r16, r32, clip=args.clip)
    print(json.dumps(res, indent=2))


if __name__ == "__main__":
    main()
