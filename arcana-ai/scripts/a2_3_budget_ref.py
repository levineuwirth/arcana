#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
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
import hashlib
import json
import math
import tempfile
from pathlib import Path

DEFAULT_CLIP = 1e-4
EXPECT_PIMC_16 = "pimc 16/160/10"
EXPECT_PIMC_32 = "pimc 32/320/10"


def sha256_file_hex(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def verify_tsv_ok(path: Path) -> None:
    ok_path = path.with_name(path.name + ".ok")
    if not ok_path.is_file():
        raise ValueError(f"missing sidecar {ok_path}")
    expected = ok_path.read_text(encoding="utf-8").strip()
    if len(expected) != 64 or any(c not in "0123456789abcdef" for c in expected):
        raise ValueError(f"{ok_path}: invalid sha256 digest {expected!r}")
    actual = sha256_file_hex(path)
    if actual != expected:
        raise ValueError(f"{path}: sha256 mismatch ({actual} != {ok_path} {expected})")


def expand_paths(inputs: list[Path], verify_ok: bool = True) -> list[Path]:
    out: list[Path] = []
    for p in inputs:
        if p.is_dir():
            tsvs = sorted(x for x in p.iterdir() if x.is_file() and x.suffix == ".tsv")
            if not tsvs:
                raise ValueError(f"no .tsv shard files found in {p}")
            tsv_stems = {x.stem for x in tsvs}
            for x in sorted(p.iterdir()):
                if x.is_file() and x.suffix == ".err" and x.stem not in tsv_stems:
                    raise ValueError(f"{p}: orphan sidecar {x.name} without matching .tsv")
            if verify_ok:
                for x in tsvs:
                    verify_tsv_ok(x)
            out.extend(tsvs)
        else:
            if p.suffix != ".tsv":
                raise ValueError(f"{p}: expected a .tsv shard file")
            if verify_ok:
                verify_tsv_ok(p)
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


def _parse_wave_cfg(path: Path, lineno: int, tokens: list[str]) -> tuple[tuple[str, str, int, int] | None, int | None]:
    """Return ((reps, set_name, shard_total, expected_games), shard_idx) if shard/games tokens exist."""
    shard_tok = next((t for t in tokens if t.startswith("shard ")), None)
    games_tok = next((t for t in tokens if t.startswith("games ")), None)
    if shard_tok is None and games_tok is None:
        return None, None
    if shard_tok is None or games_tok is None:
        raise ValueError(f"{path}:{lineno}: cfg has partial completeness header: {tokens}")
    try:
        k_str, total_str = shard_tok.split()[1].split("/")
        k, total = int(k_str), int(total_str)
        expected_games = int(games_tok.split()[1])
    except Exception as e:
        raise ValueError(f"{path}:{lineno}: malformed shard/games cfg tokens: {tokens}") from e
    reps_tok = next((t for t in tokens if t.startswith("reps ")), "")
    set_name = tokens[2] if len(tokens) > 2 else ""
    return (reps_tok, set_name, total, expected_games), k


def parse_corpus_side(
    paths: list[Path],
    expected_pimc: str | None = None,
    keep_games: set[str] | None = None,
) -> tuple[
    dict[tuple[str, int], tuple[int, int, int, float, tuple[str, ...], int]],
    dict[str, str],
]:
    """Parse `lab` rows and `end` endings from `paths`, checking `cfg` budget,
    wave shard/game completeness, unfinished games, and duplicates.
    When `keep_games` is provided, only `lab` rows and `end` rows whose `game_key`
    is in `keep_games` are retained (keeping RAM proportional to the relabel size
    while keeping full per-game decision sequences for strict prefix verification)."""
    rows: dict[tuple[str, int], tuple[int, int, int, float, tuple[str, ...], int]] = {}
    endings: dict[str, str] = {}
    seen_games: set[str] = set()
    # wave_key = (reps, set_name, shard_total, expected_games) -> [seen_shard_indices, completed_games]
    waves: dict[tuple[str, str, int, int], tuple[set[int], int]] = {}

    for path in paths:
        saw_cfg = False
        file_wave_key: tuple[str, str, int, int] | None = None
        pending_games: set[str] = set()
        file_completed = 0
        with open(path, encoding="utf-8") as f:
            for lineno, line in enumerate(f, 1):
                if line.startswith("cfg\t"):
                    saw_cfg = True
                    tokens = line.rstrip("\n").split("\t")
                    if expected_pimc is not None and expected_pimc not in tokens:
                        raise ValueError(
                            f"{path}:{lineno}: cfg row does not match expected `{expected_pimc}`: {tokens}"
                        )
                    wkey, shard_idx = _parse_wave_cfg(path, lineno, tokens)
                    if wkey is not None and shard_idx is not None:
                        file_wave_key = wkey
                        seen_shards, gcount = waves.setdefault(wkey, (set(), 0))
                        if shard_idx < 0 or shard_idx >= wkey[2]:
                            raise ValueError(f"{path}:{lineno}: shard index {shard_idx} out of range 0..{wkey[2]}")
                        if shard_idx in seen_shards:
                            raise ValueError(f"{path}:{lineno}: duplicate shard index {shard_idx}/{wkey[2]}")
                        seen_shards.add(shard_idx)
                        waves[wkey] = (seen_shards, gcount)
                    continue
                if line.startswith("game\t"):
                    parts = line.rstrip("\n").split("\t")
                    if len(parts) < 5:
                        raise ValueError(f"{path}:{lineno}: malformed game row")
                    gk = parts[1]
                    if gk in seen_games:
                        raise ValueError(f"{path}:{lineno}: duplicate game key {gk}")
                    seen_games.add(gk)
                    pending_games.add(gk)
                    continue
                if line.startswith("end\t"):
                    parts = line.rstrip("\n").split("\t")
                    if len(parts) < 5:
                        raise ValueError(f"{path}:{lineno}: malformed end row")
                    gk = parts[1]
                    if gk not in pending_games:
                        raise ValueError(f"{path}:{lineno}: end row for unknown/unopened game {gk}")
                    pending_games.remove(gk)
                    file_completed += 1
                    if keep_games is None or gk in keep_games:
                        if gk in endings:
                            raise ValueError(f"{path}:{lineno}: duplicate end row for {gk}")
                        endings[gk] = parts[3]
                    continue
                if not line.startswith("lab\t"):
                    continue
                parts = line.rstrip("\n").split("\t")
                if len(parts) < 9:
                    raise ValueError(f"{path}:{lineno}: malformed lab row")
                gk = parts[1]
                if keep_games is not None and gk not in keep_games:
                    continue
                k = (gk, int(parts[2]))
                if k in rows:
                    raise ValueError(f"{path}:{lineno}: duplicate lab row for {k}")
                _, val = _parse_lab_line(path, lineno, parts)
                rows[k] = val

        if expected_pimc is not None and not saw_cfg:
            raise ValueError(f"{path}: missing cfg row (expected `{expected_pimc}`)")
        if pending_games:
            raise ValueError(f"{path}: {len(pending_games)} unfinished games missing end row")
        if file_wave_key is not None:
            seen_shards, gcount = waves[file_wave_key]
            waves[file_wave_key] = (seen_shards, gcount + file_completed)

    for (reps, set_name, total_shards, expected_games), (seen_shards, gcount) in waves.items():
        if seen_shards != set(range(total_shards)):
            missing = sorted(set(range(total_shards)) - seen_shards)
            raise ValueError(
                f"incomplete wave ({set_name} {reps}): got {len(seen_shards)}/{total_shards} shards, missing {missing[:5]}"
            )
        if gcount != expected_games:
            raise ValueError(
                f"incomplete wave ({set_name} {reps}): got {gcount} games, cfg declared {expected_games}"
            )
    return rows, endings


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
    endings16: dict[str, str],
    endings32: dict[str, str],
    clip: float = DEFAULT_CLIP,
    counts_only: bool = False,
) -> dict:
    if not rows32:
        raise ValueError("no lab rows in 32/320 input")

    decs16: dict[str, list[int]] = {}
    for g, dec in rows16.keys():
        decs16.setdefault(g, []).append(dec)
    decs32: dict[str, list[int]] = {}
    for g, dec in rows32.keys():
        decs32.setdefault(g, []).append(dec)

    keys: list[tuple[str, int]] = []
    a32_suffix_states = 0
    a32_suffix_games = 0
    a16_suffix_states = 0
    a16_suffix_games = 0

    for g in sorted(decs32.keys()):
        if g not in decs16:
            raise ValueError(f"32/320 game {g} missing entirely from 16/160 input")
        s16 = sorted(decs16[g])
        s32 = sorted(decs32[g])
        m = min(len(s16), len(s32))
        if s16[:m] != s32[:m]:
            # Find first index where the two decision sequences diverge.
            for idx in range(m):
                if s16[idx] != s32[idx]:
                    raise ValueError(
                        f"game {g}: decision sequence diverged at pos {idx}: 16/160 dec={s16[idx]} vs 32/320 dec={s32[idx]}"
                    )
        if len(s16) < len(s32):
            end16 = endings16.get(g)
            if end16 != "wall":
                raise ValueError(
                    f"game {g}: 16/160 shorter than 32/320 ({len(s16)} vs {len(s32)}) but 16/160 ending is {end16!r}, not 'wall'"
                )
            a32_suffix_states += len(s32) - len(s16)
            a32_suffix_games += 1
        elif len(s32) < len(s16):
            end32 = endings32.get(g)
            if end32 != "wall":
                raise ValueError(
                    f"game {g}: 32/320 shorter than 16/160 ({len(s32)} vs {len(s16)}) but 32/320 ending is {end32!r}, not 'wall'"
                )
            a16_suffix_states += len(s16) - len(s32)
            a16_suffix_games += 1
        for dec in s32[:m]:
            keys.append((g, dec))

    if not keys:
        raise ValueError("no paired lab rows between 16/160 and 32/320")

    # Always validate metadata and candidate tags across all paired states.
    for k in keys:
        p16, t16, l16, _, tags16, _ = rows16[k]
        p32, t32, l32, _, tags32, _ = rows32[k]
        if (p16, t16, l16) != (p32, t32, l32):
            raise ValueError(f"metadata mismatch on {k}: 16/160={(p16, t16, l16)} vs 32/320={(p32, t32, l32)}")
        if tags16 != tags32:
            raise ValueError(f"candidate tag mismatch on {k}: 16/160={tags16} vs 32/320={tags32}")

    counts_summary = {
        "n_paired_games": len(decs32),
        "n_paired": len(keys),
        "unmatched_a32_suffix_states": a32_suffix_states,
        "unmatched_a32_suffix_games": a32_suffix_games,
        "unmatched_a16_suffix_states": a16_suffix_states,
        "unmatched_a16_suffix_games": a16_suffix_games,
    }
    if counts_only:
        return counts_summary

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
        _, _, _, v16, _, top16 = rows16[k]
        _, _, _, v32, _, top32 = rows32[k]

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
        **counts_summary,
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


def _write_ok(tsv: Path) -> Path:
    ok = tsv.with_name(tsv.name + ".ok")
    ok.write_text(sha256_file_hex(tsv) + "\n", encoding="utf-8")
    return ok


def cmd_self_test() -> None:
    def make_tsv(path: Path, pimc: str, games_block: str, shard: str = "0/1", n_games: int = 1) -> None:
        path.write_text(
            f"cfg\tcorpus\tfield\tbase 20000\treps 0..4\tshard {shard}\tstride 1\t{pimc}\tgames {n_games}\n"
            + games_block,
            encoding="utf-8",
        )

    def pair_files(p16: list[Path], p32: list[Path], counts_only: bool = False) -> dict:
        r32, e32 = parse_corpus_side(p32, expected_pimc=EXPECT_PIMC_32)
        keep_g = {g for g, _ in r32.keys()}
        r16, e16 = parse_corpus_side(p16, expected_pimc=EXPECT_PIMC_16, keep_games=keep_g)
        return compute_budget_reference(r16, r32, e16, e32, clip=1e-4, counts_only=counts_only)

    with tempfile.TemporaryDirectory() as td:
        p = Path(td)
        d16 = p / "dir16"
        d32 = p / "dir32"
        d16.mkdir()
        d32.mkdir()
        f16 = d16 / "0.tsv"
        f32 = d32 / "0.tsv"
        # Layout 1: 16 stops at 9 (wall-capped), 32 continues to 15, 20; plus an extra
        # non-relabel game field:0:9 in 16 (testing game-level streaming filter) and a
        # decided y32=1.0 state where unclipped H(y16, y32) would be +inf.
        make_tsv(
            f16,
            EXPECT_PIMC_16,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t0.6000\t0:0.6000;1:0.2000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.2000\t0:0.2000;p2:0.1000\n"
            "end\tfield:0:0\t10\twall\t-\t900.0\t0,0,0,0,0,0,0,0,0,0\n"
            "game\tfield:0:9\t0\t1\t109\t1\t2\n"
            "lab\tfield:0:9\t1\t0\t1\t2\t0\t0.0000\t0:0.0000;1:-0.1000\n"
            "end\tfield:0:9\t2\twin\t0\t1.0\t0,0\n",
            n_games=2,
        )
        make_tsv(
            f32,
            EXPECT_PIMC_32,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.0000\t0:-0.1000;p2:0.0000\n"
            "lab\tfield:0:0\t15\t0\t6\t2\t0\t0.5000\t0:0.5000;1:0.1000\n"
            "lab\tfield:0:0\t20\t1\t7\t2\t0\t0.4000\t0:0.4000;1:0.1000\n"
            "end\tfield:0:0\t21\twin\t0\t1000.0\t0\n",
            n_games=1,
        )
        ok16 = _write_ok(f16)
        _write_ok(f32)
        (d16 / "0.err").write_text("", encoding="utf-8")
        (d32 / "0.err").write_text("", encoding="utf-8")

        # Directory expansion ignores .err and .tsv.ok and verifies sha256.
        p32 = expand_paths([d32])
        p16 = expand_paths([d16])
        assert p32 == [f32] and p16 == [f16]

        # Corrupted / missing .tsv.ok and orphan .err must fail.
        ok16.write_text("0" * 64 + "\n", encoding="utf-8")
        try:
            expand_paths([d16])
            raise AssertionError("expected sha256 mismatch failure")
        except ValueError:
            pass
        _write_ok(f16)
        orphan = d16 / "1.err"
        orphan.write_text("", encoding="utf-8")
        try:
            expand_paths([d16])
            raise AssertionError("expected orphan .err failure")
        except ValueError:
            pass
        orphan.unlink()
        ok16.unlink()
        try:
            expand_paths([d16])
            raise AssertionError("expected missing .tsv.ok failure")
        except ValueError:
            pass
        _write_ok(f16)

        # Layout 1 checks (full & counts-only).
        res = pair_files(p16, p32)
        assert res["n_paired"] == 2
        assert res["unmatched_a32_suffix_states"] == 2 and res["unmatched_a32_suffix_games"] == 1
        assert res["unmatched_a16_suffix_states"] == 0 and res["unmatched_a16_suffix_games"] == 0
        assert res["decided_y32_count"] == 1
        assert res["top1_agree_count"] == 1 and abs(res["top1_agreement"] - 0.5) < 1e-12
        assert abs(res["brier_disagreement_upper_bound"] - 0.025) < 1e-12
        assert math.isfinite(res["paired_clipped_ce"]) and res["paired_clipped_excess_ce"] > 0.0
        cnt = pair_files(p16, p32, counts_only=True)
        assert "score_corr" not in cnt and cnt["n_paired"] == 2 and cnt["unmatched_a32_suffix_states"] == 2

        # Layout 2 (divergence: 16 continues 12,14; 32 continues 15,20) MUST FAIL.
        f16_div = p / "div16.tsv"
        make_tsv(
            f16_div,
            EXPECT_PIMC_16,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t0.6000\t0:0.6000;1:0.2000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.2000\t0:0.2000;p2:0.1000\n"
            "lab\tfield:0:0\t12\t0\t5\t2\t0\t0.1000\t0:0.1000;1:0.0000\n"
            "lab\tfield:0:0\t14\t1\t5\t2\t0\t0.1000\t0:0.1000;1:0.0000\n"
            "end\tfield:0:0\t15\twall\t-\t900.0\t0\n",
        )
        try:
            pair_files([f16_div], [f32])
            raise AssertionError("expected divergence failure")
        except ValueError as e:
            assert "diverged" in str(e), f"unexpected err: {e}"

        # Layout 3 (hole above last paired: 16 has 5,9,20; 32 has 5,9,15) MUST FAIL.
        f16_hole = p / "hole16.tsv"
        f32_hole = p / "hole32.tsv"
        make_tsv(
            f16_hole,
            EXPECT_PIMC_16,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t0.6000\t0:0.6000;1:0.2000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.2000\t0:0.2000;p2:0.1000\n"
            "lab\tfield:0:0\t20\t1\t7\t2\t0\t0.4000\t0:0.4000;1:0.1000\n"
            "end\tfield:0:0\t21\twin\t0\t100.0\t0\n",
        )
        make_tsv(
            f32_hole,
            EXPECT_PIMC_32,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.0000\t0:-0.1000;p2:0.0000\n"
            "lab\tfield:0:0\t15\t0\t6\t2\t0\t0.5000\t0:0.5000;1:0.1000\n"
            "end\tfield:0:0\t16\twall\t-\t2700.0\t0\n",
        )
        try:
            pair_files([f16_hole], [f32_hole])
            raise AssertionError("expected hole failure")
        except ValueError as e:
            assert "diverged" in str(e), f"unexpected err: {e}"

        # Layout 4 (16 longer than 32, where 32 ended at wall): MUST count a16 suffix.
        f16_long = p / "long16.tsv"
        f32_short = p / "short32.tsv"
        make_tsv(
            f16_long,
            EXPECT_PIMC_16,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t0.6000\t0:0.6000;1:0.2000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.2000\t0:0.2000;p2:0.1000\n"
            "lab\tfield:0:0\t15\t0\t6\t2\t0\t0.3000\t0:0.3000;1:0.1000\n"
            "end\tfield:0:0\t16\twin\t0\t500.0\t0\n",
        )
        make_tsv(
            f32_short,
            EXPECT_PIMC_32,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.0000\t0:-0.1000;p2:0.0000\n"
            "end\tfield:0:0\t10\twall\t-\t2700.0\t0\n",
        )
        res4 = pair_files([f16_long], [f32_short])
        assert res4["n_paired"] == 2
        assert res4["unmatched_a16_suffix_states"] == 1 and res4["unmatched_a16_suffix_games"] == 1
        assert res4["unmatched_a32_suffix_states"] == 0

        # Non-wall shorter ending MUST FAIL (even with matching prefix).
        f32_nonwall = p / "nonwall32.tsv"
        make_tsv(
            f32_nonwall,
            EXPECT_PIMC_32,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t9\t1\t4\t3\t1\t0.0000\t0:-0.1000;p2:0.0000\n"
            "end\tfield:0:0\t10\twin\t0\t100.0\t0\n",
        )
        try:
            pair_files([f16_long], [f32_nonwall])
            raise AssertionError("expected non-wall truncation failure")
        except ValueError as e:
            assert "not 'wall'" in str(e), f"unexpected err: {e}"

        # Incomplete wave (declares 0/2 shards or wrong game count) MUST FAIL.
        f_inc = p / "inc32.tsv"
        make_tsv(
            f_inc,
            EXPECT_PIMC_32,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "end\tfield:0:0\t6\twin\t0\t1.0\t0\n",
            shard="0/2",
            n_games=1,
        )
        try:
            parse_corpus_side([f_inc], expected_pimc=EXPECT_PIMC_32)
            raise AssertionError("expected incomplete shard wave failure")
        except ValueError as e:
            assert "incomplete wave" in str(e), f"unexpected err: {e}"

        # Swapped cfg, duplicate lab, tag mismatch must all fail.
        try:
            parse_corpus_side([f16], expected_pimc=EXPECT_PIMC_32)
            raise AssertionError("expected swapped cfg failure")
        except ValueError:
            pass

        f_dup = p / "s32_dup.tsv"
        make_tsv(
            f_dup,
            EXPECT_PIMC_32,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;1:0.1000\n"
            "end\tfield:0:0\t6\twin\t0\t1.0\t0\n",
        )
        try:
            parse_corpus_side([f_dup], expected_pimc=EXPECT_PIMC_32)
            raise AssertionError("expected duplicate lab failure")
        except ValueError:
            pass

        f_bad = p / "s32_bad.tsv"
        make_tsv(
            f_bad,
            EXPECT_PIMC_32,
            "game\tfield:0:0\t0\t1\t100\t1\t2\n"
            "lab\tfield:0:0\t5\t0\t3\t4\t0\t1.0000\t0:1.0000;p3:0.1000\n"
            "end\tfield:0:0\t6\twin\t0\t1.0\t0\n",
        )
        try:
            pair_files([f16], [f_bad])
            raise AssertionError("expected tag mismatch failure")
        except ValueError:
            pass

    print(
        "self-test: OK (verified .tsv/.tsv.ok/.err listing, wave completeness, "
        "strict two-sided prefix + wall-cap pairing across all 4 layouts, "
        "exact Brier upper bound, finite clipped CE, cfg/dup/tag guards pass)"
    )


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--a16", nargs="+", type=Path)
    ap.add_argument("--a32", nargs="+", type=Path)
    ap.add_argument("--clip", type=float, default=DEFAULT_CLIP)
    ap.add_argument("--counts-only", action="store_true", help="Print pairing/suffix counts only (no label metrics)")
    args = ap.parse_args()

    if args.self_test:
        cmd_self_test()
        return
    if not args.a16 or not args.a32:
        ap.error("--a16 and --a32 are required unless --self-test is passed")

    # Parse 32/320 first so --a16 streaming retains all rows of paired games (not
    # just paired keys), allowing strict prefix & two-sided wall-cap verification.
    r32, e32 = parse_corpus_side(expand_paths(args.a32), expected_pimc=EXPECT_PIMC_32)
    keep_games = {g for g, _ in r32.keys()}
    r16, e16 = parse_corpus_side(expand_paths(args.a16), expected_pimc=EXPECT_PIMC_16, keep_games=keep_games)
    res = compute_budget_reference(r16, r32, e16, e32, clip=args.clip, counts_only=args.counts_only)
    print(json.dumps(res, indent=2))


if __name__ == "__main__":
    main()
