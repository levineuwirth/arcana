#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""Belt-and-suspenders verifier for the *landed* arcana-cards catalog.

`verify_dir` grades candidate sources in a cardgen run dir. This tool
grades the bytes that are actually committed under
`arcana-cards/src/<set>/<slug>.rs`, so a catalog can be re-attested
independently of whatever run dir produced it (e.g. after an engine
or structural-harness change tightens Layer 2).

It does NOT reimplement verification. It stages each landed card into
the flat `<idx>_<slug>.rs` layout `verify_dir` expects, then runs the
already-vetted `verify_dir --batch` against those staged catalog
bytes. The set→module mapping is imported from `land_cards.py` so it
can never drift from how cards were landed.

Manifest = the deterministic Scryfall expectation set
(`bakeoff --dump-prompts`, card_seed 0). Cards present in the catalog
but absent from the manifest are reported as `unmapped` (can't be
attested without an expectation row); manifest rows with no landed
file are simply `not_landed` and ignored in the pass/fail tally.

Usage:
    python3 arcana-gen/scripts/verify_catalog.py \
        [--manifest target/cardgen/run01/manifest.jsonl] \
        [--cards-src arcana-cards/src] [--report PATH] [--no-batch]

Exit code is non-zero iff a landed, manifest-mapped card fails.
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Mapping
from pathlib import Path

# Reuse the exact set→module-ident rule cards were landed with.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from land_cards import landed_filename, mod_ident  # noqa: E402

REPO = Path(__file__).resolve().parents[2]


def _cargo_metadata_target_dir(repo: Path) -> Path | None:
    """Ask Cargo for `target_directory` (honors build.target-dir in config)."""
    try:
        proc = subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1"],
            cwd=repo,
            capture_output=True,
            text=True,
            check=True,
        )
        data = json.loads(proc.stdout)
        td = data.get("target_directory")
        return Path(td) if td else None
    except (OSError, subprocess.SubprocessError, ValueError):
        return None


def resolve_verify_dir_bin(
    repo: Path = REPO,
    env: Mapping[str, str] | None = None,
    *,
    use_cargo_metadata: bool | None = None,
) -> Path:
    """Resolve the `verify_dir` debug binary respecting CARGO_TARGET_DIR and Cargo config."""
    src = os.environ if env is None else env
    raw = src.get("CARGO_TARGET_DIR", "").strip()
    if raw:
        target_dir = Path(raw)
        if not target_dir.is_absolute():
            target_dir = repo / target_dir
    else:
        query_meta = (env is None) if use_cargo_metadata is None else use_cargo_metadata
        meta_dir = _cargo_metadata_target_dir(repo) if query_meta else None
        target_dir = meta_dir if meta_dir is not None else (repo / "target")
    return target_dir / "debug" / "verify_dir"


def build_verify_dir(bin_path: Path | None = None) -> Path:
    resolved = resolve_verify_dir_bin() if bin_path is None else bin_path
    print("verify_catalog: ensuring verify_dir is up to date …")
    subprocess.run(
        ["cargo", "build", "-q", "-p", "arcana-gen", "--bin", "verify_dir"],
        cwd=REPO, check=True,
    )
    return resolved


def landed_path(cards_src: Path, set_code: str, slug: str) -> Path:
    """Where landing wrote the card of this manifest row."""
    return cards_src / mod_ident(set_code) / landed_filename(slug)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--manifest", type=Path,
                    default=REPO / "target/cardgen/run01/manifest.jsonl",
                    help="deterministic manifest.jsonl (card_seed 0)")
    ap.add_argument("--cards-src", type=Path,
                    default=REPO / "arcana-cards" / "src",
                    help="catalog source root (default: arcana-cards/src)")
    ap.add_argument("--report", type=Path,
                    help="copy the per-card JSONL report here")
    ap.add_argument("--no-batch", action="store_true",
                    help="serial verify (default: batched)")
    ap.add_argument("--self-test", action="store_true",
                    help="run internal path-resolution self-tests and exit")
    args = ap.parse_args()

    if args.self_test:
        return _self_test()

    if not args.manifest.exists():
        print(f"manifest not found: {args.manifest}\n"
              f"  generate one (deterministic) with:\n"
              f"  cargo run -q -p arcana-gen --bin bakeoff -- "
              f"--dump-prompts <dir> --tiers 1,2 "
              f"--shapes vanilla,french-vanilla --all-sets "
              f"--sample-size-per-tier 100000 --t4-control 0 "
              f"--no-preflight --card-seed 0", file=sys.stderr)
        return 2

    rows = [json.loads(l) for l in args.manifest.read_text().splitlines() if l.strip()]
    supported = [r for r in rows if r.get("supported")]

    verify_bin = build_verify_dir()

    staged = 0
    not_landed = 0
    with tempfile.TemporaryDirectory(prefix="verify_catalog_") as td:
        stage = Path(td)
        # verify_dir reads <dir>/manifest.jsonl and writes the report
        # there; point it at the hermetic staging dir so the real
        # run dirs are never touched.
        shutil.copyfile(args.manifest, stage / "manifest.jsonl")
        for r in supported:
            landed = landed_path(args.cards_src, r["set"], r["slug"])
            if not landed.exists():
                not_landed += 1
                continue
            # Exact layout verify_dir pairs by: {idx:03}_{slug}.rs.
            shutil.copyfile(landed, stage / f"{r['idx']:03d}_{r['slug']}.rs")
            staged += 1

        if staged == 0:
            print("no landed catalog cards mapped to manifest rows")
            return 2

        cmd = [str(verify_bin), "--dir", str(stage)]
        if not args.no_batch:
            cmd.append("--batch")
        print(f"verify_catalog: attesting {staged} landed card(s) "
              f"({not_landed} manifest rows not landed) …")
        subprocess.run(cmd, check=False)

        report_path = stage / "verify-report.jsonl"
        rep = [json.loads(l) for l in report_path.read_text().splitlines() if l.strip()]
        if args.report:
            shutil.copyfile(report_path, args.report)

    # Catalog-scoped tally: only rows we actually staged (landed +
    # mapped). NotGenerated here == manifest row we didn't stage.
    landed_rows = [x for x in rep if x["outcome"] != "not_generated"]
    by = {}
    fails = []
    for x in landed_rows:
        by[x["outcome"]] = by.get(x["outcome"], 0) + 1
        if x["outcome"] != "passed":
            fails.append(x)

    total = len(landed_rows)
    passed = by.get("passed", 0)
    print("\n=== verify_catalog summary (landed catalog only) ===")
    print(f"  landed & attested : {total}")
    print(f"  passed            : {passed}"
          f"  ({100.0 * passed / total:.1f}%)" if total else "  passed: 0")
    for layer in ("layer1_failed", "layer2_failed", "layer3_failed"):
        if by.get(layer):
            print(f"  {layer:<18}: {by[layer]}")
    if fails:
        print("\n  FAILING LANDED CARDS (catalog is not clean):")
        for x in sorted(fails, key=lambda x: x["idx"])[:50]:
            print(f"    [{x['outcome']:<13}] {x['idx']:>4} {x['slug']}")
        if len(fails) > 50:
            print(f"    … and {len(fails) - 50} more")
        return 1

    print("\n  catalog clean — every landed, manifest-mapped card passes "
          "strict 3-layer verify.")
    return 0


def _self_test() -> int:
    fake_repo = Path("/tmp/arcana-test-repo")
    # Unset -> falls back to <repo>/target/debug/verify_dir
    assert resolve_verify_dir_bin(fake_repo, {}) == (
        fake_repo / "target" / "debug" / "verify_dir"
    )
    # Empty / whitespace -> same fallback as Cargo
    assert resolve_verify_dir_bin(fake_repo, {"CARGO_TARGET_DIR": "  "}) == (
        fake_repo / "target" / "debug" / "verify_dir"
    )
    # Absolute CARGO_TARGET_DIR -> honored verbatim
    assert resolve_verify_dir_bin(
        fake_repo, {"CARGO_TARGET_DIR": "/var/build/cargo-target"}
    ) == Path("/var/build/cargo-target/debug/verify_dir")
    # Relative CARGO_TARGET_DIR -> resolved relative to repo root
    assert resolve_verify_dir_bin(
        fake_repo, {"CARGO_TARGET_DIR": "alt-target"}
    ) == (fake_repo / "alt-target" / "debug" / "verify_dir")
    # Cargo metadata lookup on the live workspace resolves debug/verify_dir
    live = resolve_verify_dir_bin(REPO, env={}, use_cargo_metadata=True)
    assert live.parts[-2:] == ("debug", "verify_dir"), f"unexpected live path: {live}"
    # A landed card is looked for where landing wrote it: a digit-leading
    # slug under its prefix. "+2 Mace" is the one such card in the catalog.
    src = REPO / "arcana-cards" / "src"
    assert landed_path(src, "afr", "2_mace") == src / "afr" / "plus_2_mace.rs"
    assert landed_path(src, "afr", "2_mace").exists(), "+2 Mace is landed"
    assert landed_path(src, "lea", "grizzly_bears") == src / "lea" / "grizzly_bears.rs"
    print("verify_catalog.py self-test OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
